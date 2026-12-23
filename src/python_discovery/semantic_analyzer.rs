//! Semantic analysis for test discovery with import resolution.

use ruff_python_ast::{
    helpers::{map_callable, map_subscript},
    name::UnqualifiedName,
    Expr, ModModule, Stmt, StmtAnnAssign, StmtClassDef,
};
use ruff_python_parser::parse_module;
use ruff_python_stdlib::sys::is_known_standard_library;
use ruff_text_size::{Ranged, TextSize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use crate::collection::error::{CollectionError, CollectionResult, CollectionWarning};
use crate::python_discovery::{
    cases::{
        combine_and_expand_specs, parse_decorators_for_cases, parse_decorators_to_specs,
        MethodCasesInfo,
    },
    constant_resolver::ConstantResolver,
    discovery::{
        class_has_init, collect_test_methods, require_pytest_collection, TestDiscoveryConfig,
        TestInfo,
    },
    module_resolver::ModuleResolver,
};

/// Resolved base class information
#[derive(Debug, Clone)]
struct ResolvedBaseClass {
    module_path: Vec<String>,
    class_name: String,
    /// Start of the referencing class, when both are in the same module. Imported classes may
    /// require loading additional modules.
    local_to: Option<TextSize>,
}

/// Lightweight test method information for caching.
///
/// Stores method-level specs (not expanded) so they can be combined with
/// child class decorators during inheritance.
#[derive(Debug, Clone)]
pub(crate) struct TestMethodInfo {
    pub(crate) name: String,
    /// Method-level decorator specs (not yet combined with class decorators)
    pub(crate) method_specs: MethodCasesInfo,
}

/// Test class information including methods
#[derive(Debug, Clone)]
struct TestClassInfo {
    start: TextSize,
    has_init: bool,
    test_methods: Vec<TestMethodInfo>,
    /// Test names bound to something that is not a test, which hides an inherited test
    hidden_tests: Vec<String>,
    base_classes: Vec<ResolvedBaseClass>,
    /// Class-level decorator specs
    class_specs: MethodCasesInfo,
}

impl TestClassInfo {
    /// Another name for a class, which inherits the same tests as an empty subclass.
    fn alias(start: TextSize, target: ResolvedBaseClass) -> Self {
        Self {
            start,
            has_init: false,
            test_methods: vec![],
            hidden_tests: vec![],
            base_classes: vec![target],
            class_specs: Ok(vec![]),
        }
    }
}

/// The project classes that a class inherits from, in method resolution order
#[derive(Default)]
struct Ancestors {
    classes: Vec<Rc<TestClassInfo>>,
    is_unittest: bool,
}

/// Enhanced test discovery with semantic analysis
pub(crate) struct SemanticTestDiscovery<'a> {
    config: &'a TestDiscoveryConfig,
    path: &'a Path,
    module_resolver: ModuleResolver,
    /// Definitions of each class by module path and class name, last one first
    class_cache: HashMap<(Vec<String>, String), Vec<Rc<TestClassInfo>>>,
    loaded_modules: HashSet<Vec<String>>,
    /// Warnings collected during discovery
    warnings: Vec<CollectionWarning>,
    runtime_parameters: bool,
}

impl<'a> SemanticTestDiscovery<'a> {
    pub(crate) fn new(
        config: &'a TestDiscoveryConfig,
        path: &'a Path,
        module_resolver: ModuleResolver,
    ) -> Self {
        Self {
            config,
            path,
            module_resolver,
            class_cache: HashMap::new(),
            loaded_modules: HashSet::new(),
            warnings: Vec::new(),
            runtime_parameters: false,
        }
    }

    /// Discover tests in a module with full import resolution
    pub(crate) fn discover_tests(
        mut self,
        source: &str,
        module_path: &[String],
    ) -> CollectionResult<(Vec<TestInfo>, Vec<CollectionWarning>)> {
        // Parse the module
        let parsed = parse_module(source).map_err(|e| {
            CollectionError::ParseError(format!("Failed to parse {}: {:?}", self.path.display(), e))
        })?;

        let ast_module = parsed.into_syntax();

        // Build constant resolver for this module
        let resolver = ConstantResolver::from_module_with_imports(
            &ast_module,
            module_path,
            self.module_resolver.clone(),
            self.path,
        );

        // First pass: collect test classes
        let classes = self.collect_test_classes(&ast_module, module_path, &resolver)?;

        // Second pass: resolve inheritance and collect all tests
        let mut all_tests = Vec::new();

        // Collect module-level test functions
        for stmt in &ast_module.body {
            if let Stmt::FunctionDef(func) = stmt {
                if self.config.is_test_function(func.name.as_str()) {
                    let cases_expansion =
                        parse_decorators_for_cases(&func.decorator_list, &resolver, None);
                    all_tests.push(TestInfo {
                        name: func.name.to_string(),
                        class_name: None,
                        cases_expansion,
                    });
                }
            }
        }

        // Collect test methods from classes
        for (class_def, info) in classes {
            all_tests.extend(self.collect_class_tests(class_def, &info)?);
        }

        if self.runtime_parameters || resolver.has_runtime_parameters() {
            require_pytest_collection(
                &mut all_tests,
                "runtime fixtures, markers, or pytest_generate_tests",
            );
        }

        Ok((all_tests, self.warnings))
    }

    /// Collect test classes in the current module, caching them and the local classes they inherit from
    fn collect_test_classes<'m>(
        &mut self,
        module: &'m ModModule,
        module_path: &[String],
        resolver: &ConstantResolver,
    ) -> CollectionResult<Vec<(&'m StmtClassDef, Rc<TestClassInfo>)>> {
        let mut classes = Vec::new();
        // Subclasses follow their bases, so walking backwards finds the helper classes that test classes
        // inherit from. Others are skipped, because resolving their decorators could load more modules.
        let mut local_bases = HashSet::new();
        for stmt in module.body.iter().rev() {
            let Some(name) = bound_class_name(stmt) else {
                continue;
            };
            let test_class = stmt
                .as_class_def_stmt()
                .filter(|class| self.config.is_test_class(&class.name));
            if test_class.is_none() && !local_bases.contains(name) {
                continue;
            }
            for base in test_class.iter().flat_map(|class| class.bases()) {
                resolver.imported_class(map_subscript(base))?;
            }
            let Some(info) = self.class_info(stmt, module_path, resolver) else {
                continue;
            };
            let info = Rc::new(info);
            local_bases.extend(
                info.base_classes
                    .iter()
                    .filter(|base| base.local_to.is_some())
                    .map(|base| base.class_name.clone()),
            );
            self.class_cache
                .entry((module_path.to_vec(), name.to_string()))
                .or_default()
                .push(Rc::clone(&info));
            if let Some(class_def) = test_class {
                classes.push((class_def, info));
            }
        }
        classes.reverse();

        Ok(classes)
    }

    /// The class that a statement defines or gives another name.
    fn class_info(
        &self,
        stmt: &Stmt,
        module_path: &[String],
        resolver: &ConstantResolver,
    ) -> Option<TestClassInfo> {
        let resolve = |base| Self::resolve_base_class(base, stmt.start(), module_path, resolver);
        let class_def = match stmt {
            Stmt::ClassDef(class_def) => class_def,
            Stmt::Assign(assign) => {
                return resolve(&assign.value)
                    .map(|target| TestClassInfo::alias(assign.start(), target));
            }
            _ => return None,
        };
        let hidden_tests = self.hidden_tests(class_def);
        let mut test_methods = collect_test_methods(class_def, self.config, resolver);
        test_methods.retain(|method| !hidden_tests.contains(&method.name));
        Some(TestClassInfo {
            start: class_def.start(),
            has_init: class_has_init(class_def),
            test_methods,
            hidden_tests,
            class_specs: parse_decorators_to_specs(
                &class_def.decorator_list,
                resolver,
                Some(class_def.name.as_str()),
            ),
            base_classes: class_def.bases().iter().filter_map(resolve).collect(),
        })
    }

    /// The test names whose last binding in the class body is not a test, such as `test_name = None` or a
    /// fixture.
    fn hidden_tests(&self, class_def: &StmtClassDef) -> Vec<String> {
        let mut is_test = HashMap::new();
        for stmt in &class_def.body {
            let (targets, value) = match stmt {
                Stmt::FunctionDef(func) => {
                    let mut decorators = func.decorator_list.iter();
                    let hides = decorators.any(|decorator| hides_test(&decorator.expression));
                    is_test.insert(func.name.as_str(), !hides);
                    continue;
                }
                Stmt::ClassDef(class) => {
                    is_test.insert(class.name.as_str(), false);
                    continue;
                }
                Stmt::Assign(assign) => (assign.targets.as_slice(), &assign.value),
                Stmt::AnnAssign(StmtAnnAssign {
                    target,
                    value: Some(value),
                    ..
                }) => (std::slice::from_ref(target.as_ref()), value),
                _ => continue,
            };
            for name in targets.iter().filter_map(Expr::as_name_expr) {
                is_test.insert(name.id.as_str(), could_be_function(value));
            }
        }
        is_test
            .into_iter()
            .filter(|(name, is_test)| !is_test && self.config.is_test_function(name))
            .map(|(name, _)| name.to_string())
            .collect()
    }

    /// Collect all tests from a class, including inherited ones
    fn collect_class_tests(
        &mut self,
        class_def: &StmtClassDef,
        info: &TestClassInfo,
    ) -> CollectionResult<Vec<TestInfo>> {
        let class_name = class_def.name.as_str();

        let ancestors = self.collect_ancestors(info, &mut Vec::new())?;
        let classes = std::iter::once(info).chain(ancestors.classes.iter().map(Rc::as_ref));
        // unittest calls the constructor itself, so pytest collects those classes anyway.
        if !ancestors.is_unittest && classes.clone().any(|class| class.has_init) {
            // Add warning about skipped class
            let warning = CollectionWarning {
                file_path: self.path.to_string_lossy().into_owned(),
                line: class_def.range().start().to_u32() as usize + 1, // Convert 0-based to 1-based
                message: format!(
                    "cannot collect test class '{}' because it has a __init__ constructor",
                    class_name
                ),
                cannot_expand_nodeid: None,
            };
            self.warnings.push(warning);
            return Ok(vec![]);
        }

        // A class also has the marks of its bases, which pytest applies first.
        let class_specs = classes
            .clone()
            .map(|class| class.class_specs.clone())
            .collect::<Result<Vec<_>, _>>()
            .map(|specs| specs.concat());

        // The first class in resolution order that binds a name decides what it is. Collecting backwards
        // and then reversing lists the tests of base classes first, as pytest does.
        let mut names = HashSet::new();
        let mut methods = Vec::new();
        for class in classes {
            names.extend(class.hidden_tests.iter().map(String::as_str));
            for method in class.test_methods.iter().rev() {
                if names.insert(method.name.as_str()) {
                    methods.push(method.clone());
                }
            }
        }

        methods.reverse();
        if ancestors.is_unittest {
            // unittest's own loader sorts them, and pytest uses it.
            methods.sort_by(|a, b| a.name.cmp(&b.name));
        }

        Ok(methods
            .into_iter()
            .map(|method| {
                let cases_expansion = combine_and_expand_specs(&class_specs, &method.method_specs);
                TestInfo {
                    name: method.name,
                    class_name: Some(class_name.to_string()),
                    cases_expansion,
                }
            })
            .collect())
    }

    /// Resolve the bases of a class, detecting cycles along the current ancestry path.
    fn collect_ancestors(
        &mut self,
        info: &TestClassInfo,
        path: &mut Vec<Rc<TestClassInfo>>,
    ) -> CollectionResult<Ancestors> {
        match self.resolve_ancestors(info, path) {
            // The constructor excludes the class anyway, so problems with its bases do not matter.
            Err(_) if info.has_init => Ok(Ancestors::default()),
            ancestors => ancestors,
        }
    }

    fn resolve_ancestors(
        &mut self,
        info: &TestClassInfo,
        path: &mut Vec<Rc<TestClassInfo>>,
    ) -> CollectionResult<Ancestors> {
        let mut ancestors = Ancestors::default();
        for base in &info.base_classes {
            let Some(base_info) = self.load_base_class(base)? else {
                // Classes outside the project are not read, so unittest's and those built on it
                // (Django, Twisted) are recognized by name.
                ancestors.is_unittest |= base.class_name.ends_with("TestCase");
                continue;
            };
            if path.iter().any(|class| Rc::ptr_eq(class, &base_info)) {
                return Err(CollectionError::ParseError(format!(
                    "Circular inheritance detected in class hierarchy involving '{}'",
                    base.class_name
                )));
            }
            path.push(Rc::clone(&base_info));
            let inherited = self.collect_ancestors(&base_info, path);
            path.pop();
            let inherited = inherited?;

            ancestors.is_unittest |= inherited.is_unittest;
            // Approximates Python's C3 order: a shared ancestor moves behind the last base that inherits
            // from it, so that an override in any branch wins.
            let classes: Vec<_> = std::iter::once(base_info)
                .chain(inherited.classes)
                .collect();
            ancestors
                .classes
                .retain(|class| !classes.iter().any(|other| Rc::ptr_eq(class, other)));
            ancestors.classes.extend(classes);
        }
        Ok(ancestors)
    }

    fn load_base_class(
        &mut self,
        base: &ResolvedBaseClass,
    ) -> CollectionResult<Option<Rc<TestClassInfo>>> {
        if base.local_to.is_none() {
            if self.is_stdlib_module_to_skip(&base.module_path) {
                return Ok(None);
            }
            self.ensure_module_loaded(&base.module_path)?;
        }
        let key = (base.module_path.clone(), base.class_name.clone());
        Ok(self.class_cache.get(&key).and_then(|definitions| {
            // A class can extend an earlier class of the same name, so a local reference means the
            // closest definition above it.
            definitions
                .iter()
                .find(|class| base.local_to.is_none_or(|start| class.start < start))
                .or_else(|| {
                    // Test classes that inherit from each other are an error. Otherwise, a binding that is
                    // not visible here, such as a star import, must come first.
                    let is_test_class = self.config.is_test_class(&base.class_name);
                    definitions
                        .first()
                        .filter(|class| is_test_class && base.local_to != Some(class.start))
                })
                .cloned()
        }))
    }

    /// Ensure a module is loaded and its test classes are cached
    fn ensure_module_loaded(&mut self, module_path: &[String]) -> CollectionResult<()> {
        // Check if we've already loaded this module
        if self.loaded_modules.contains(module_path) {
            return Ok(());
        }

        match self.module_resolver.resolve_and_load(module_path) {
            Ok(parsed_module) => {
                // Build resolver for constants in this external module
                let external_resolver = ConstantResolver::from_module_with_imports(
                    &parsed_module.module,
                    module_path,
                    self.module_resolver.clone(),
                    &parsed_module.path,
                );
                self.runtime_parameters |= external_resolver.has_runtime_parameters();

                // Extract test class information without storing the module. Any class in it might be
                // used as a base class, whether or not it matches the test patterns.
                let mut classes: HashMap<_, Vec<_>> = HashMap::new();
                for stmt in parsed_module.module.body.iter().rev() {
                    let info = self.class_info(stmt, module_path, &external_resolver);
                    if let Some((name, info)) = bound_class_name(stmt).zip(info) {
                        classes
                            .entry((module_path.to_vec(), name.to_string()))
                            .or_default()
                            .push(Rc::new(info));
                    }
                }
                for (name, (target_path, class_name)) in external_resolver.imported_members() {
                    let target = ResolvedBaseClass {
                        module_path: target_path,
                        class_name,
                        local_to: None,
                    };
                    classes
                        .entry((module_path.to_vec(), name))
                        .or_default()
                        .push(Rc::new(TestClassInfo::alias(TextSize::default(), target)));
                }
                self.class_cache.extend(classes);
            }
            // External or unresolvable modules are marked as attempted below.
            Err(CollectionError::ImportError(_)) => {}
            // Python can still import a module in another encoding, so its subclasses keep their own tests.
            Err(CollectionError::IoError(error)) => self.warnings.push(CollectionWarning {
                file_path: self.path.to_string_lossy().into_owned(),
                line: 1,
                message: format!(
                    "cannot collect tests inherited from module '{}': {error}",
                    module_path.join(".")
                ),
                cannot_expand_nodeid: None,
            }),
            Err(e) => return Err(e),
        }

        // Mark module as loaded
        self.loaded_modules.insert(module_path.to_vec());

        Ok(())
    }

    /// Resolve a base class expression to module path and class name
    fn resolve_base_class(
        base_expr: &Expr,
        class_start: TextSize,
        current_module_path: &[String],
        resolver: &ConstantResolver,
    ) -> Option<ResolvedBaseClass> {
        let base = map_subscript(base_expr);
        if let Some((module_path, class_name)) = resolver.imported_class(base).ok()? {
            return Some(ResolvedBaseClass {
                module_path,
                class_name,
                local_to: None,
            });
        }
        let Expr::Name(name) = base else {
            return None;
        };
        Some(ResolvedBaseClass {
            module_path: current_module_path.to_vec(),
            class_name: name.id.to_string(),
            local_to: Some(class_start),
        })
    }

    /// Check if a module should be skipped for inheritance analysis.
    ///
    /// Uses ruff's comprehensive stdlib detection to skip all standard library modules,
    /// since the module resolver can only resolve project-local modules.
    fn is_stdlib_module_to_skip(&self, module_path: &[String]) -> bool {
        module_path
            .first()
            .is_some_and(|name| is_known_standard_library(11, name))
    }
}

/// The name of the class that a statement defines, or of another name for a class.
fn bound_class_name(stmt: &Stmt) -> Option<&str> {
    match stmt {
        Stmt::ClassDef(class_def) => Some(class_def.name.as_str()),
        Stmt::Assign(assign) => match (assign.targets.as_slice(), assign.value.as_ref()) {
            ([Expr::Name(name)], Expr::Name(_) | Expr::Attribute(_)) => Some(name.id.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a value assigned in a class body can be a test function. If it can, an inherited test of that
/// name stays in place.
fn could_be_function(value: &Expr) -> bool {
    match value {
        Expr::Name(name) => name.id != "NotImplemented",
        Expr::Call(_) => !hides_test(value),
        Expr::Attribute(_)
        | Expr::BoolOp(_)
        | Expr::If(_)
        | Expr::Lambda(_)
        | Expr::Subscript(_) => true,
        _ => false,
    }
}

/// Whether a decorator, or a call to it, produces a fixture or property, which pytest does not run as a test.
fn hides_test(decorator: &Expr) -> bool {
    UnqualifiedName::from_expr(map_callable(decorator)).is_some_and(|name| match name.segments() {
        // Any name can be a marker, as in `@pytest.mark.property`.
        [.., "mark", _] => false,
        [.., "fixture" | "property" | "cached_property" | "setter" | "getter" | "deleter"] => true,
        _ => false,
    })
}
