//! Semantic analysis for test discovery with import resolution.

use ruff_python_ast::{
    helpers::{any_over_body, map_callable, map_subscript},
    name::{Name, UnqualifiedName},
    Expr, ModModule, Stmt, StmtAnnAssign, StmtClassDef, StmtFunctionDef,
};
use ruff_python_parser::parse_module;
use ruff_python_stdlib::sys::is_known_standard_library;
use ruff_text_size::{Ranged, TextSize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use crate::collection::error::{CollectionError, CollectionResult, CollectionWarning};
use crate::python_discovery::{
    cases::{combine_and_expand_specs, parse_decorators_to_specs, MethodCasesInfo},
    constant_resolver::ConstantResolver,
    discovery::{require_pytest_collection, DiscoveredModule, TestDiscoveryConfig, TestInfo},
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
struct TestMethodInfo {
    name: String,
    /// Method-level decorator specs (not yet combined with class decorators)
    method_specs: MethodCasesInfo,
}

/// What a name in a class body is bound to
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Member {
    Function,
    /// Not a test under any name, such as `None`, a fixture or a property
    Other,
    /// A method or property that a subclass has to replace
    Abstract,
}

/// Test class information including methods
#[derive(Debug, Clone)]
struct TestClassInfo {
    start: TextSize,
    /// Whether the class itself makes `abc.ABCMeta` its metaclass
    is_abc: bool,
    /// Value of `__test__`, with which a class and its subclasses can opt out of collection
    test_flag: Option<bool>,
    test_methods: Vec<TestMethodInfo>,
    /// What the last binding of each name in the class body is
    members: HashMap<Name, Member>,
    /// None for a base that is not a plain name, such as a call
    base_classes: Vec<Option<ResolvedBaseClass>>,
    /// Class-level decorator specs
    class_specs: MethodCasesInfo,
}

impl TestClassInfo {
    /// Another name for a class, which inherits the same tests as an empty subclass.
    fn alias(start: TextSize, target: ResolvedBaseClass) -> Self {
        Self {
            start,
            is_abc: false,
            test_flag: None,
            test_methods: vec![],
            members: HashMap::new(),
            base_classes: vec![Some(target)],
            class_specs: Ok(vec![]),
        }
    }

    /// The constructor for which pytest refuses to collect a class.
    fn constructor(&self) -> Option<&'static str> {
        ["__init__", "__new__"]
            .into_iter()
            .find(|name| self.members.contains_key(*name))
    }
}

/// The project classes that a class inherits from, in method resolution order
#[derive(Default)]
struct Ancestors {
    classes: Vec<Rc<TestClassInfo>>,
    is_unittest: bool,
    /// Whether some base could not be found
    has_unknown: bool,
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
    can_skip: bool,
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
            can_skip: false,
        }
    }

    /// Discover tests in a module with full import resolution
    pub(crate) fn discover_tests(
        mut self,
        source: &str,
        module_path: &[String],
    ) -> CollectionResult<DiscoveredModule> {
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
                if self.config.is_test_function(func.name.as_str())
                    && function_member(func) == Member::Function
                {
                    let specs = parse_decorators_to_specs(&func.decorator_list, &resolver, None);
                    all_tests.push(TestInfo {
                        name: func.name.to_string(),
                        class_name: None,
                        cases_expansion: combine_and_expand_specs(&Ok(vec![]), &specs),
                    });
                }
            }
        }

        // Collect test methods from classes
        let (mut line, mut counted) = (1, 0);
        for (class_def, info) in classes {
            let start = class_def.start().to_usize();
            line += source[counted..start].matches('\n').count();
            counted = start;
            all_tests.extend(self.collect_class_tests(class_def, &info, line)?);
        }

        if self.runtime_parameters || resolver.has_runtime_parameters() {
            require_pytest_collection(
                &mut all_tests,
                "runtime fixtures, markers, or pytest_generate_tests",
            );
        }

        Ok(DiscoveredModule {
            tests: all_tests,
            warnings: self.warnings,
            can_skip: self.can_skip || can_skip(&ast_module),
        })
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
        let mut defined = HashSet::new();
        let mut test_flags = HashMap::new();
        for stmt in module.body.iter().rev() {
            match stmt {
                Stmt::Delete(delete) => {
                    let names = delete.targets.iter().filter_map(Expr::as_name_expr);
                    defined.extend(names.map(|name| name.id.as_str()));
                }
                Stmt::Assign(assign) => {
                    if let [Expr::Attribute(target)] = assign.targets.as_slice() {
                        if let (Expr::Name(class), "__test__") = (&*target.value, &*target.attr) {
                            test_flags
                                .entry(class.id.as_str())
                                .or_insert(can_be_true(&assign.value));
                        }
                    }
                }
                _ => {}
            }
            let Some(name) = bound_class_name(stmt) else {
                continue;
            };
            // Only the last definition of a name is left when pytest looks at the module. It collects
            // unittest classes under any name, but resolving the bases of every class would load more
            // modules, so only the default prefix is checked for them.
            let test_class = stmt.as_class_def_stmt().filter(|class| {
                (self.config.is_test_class(&class.name) || class.name.starts_with("Test"))
                    && defined.insert(class.name.as_str())
            });
            if test_class.is_none() && !local_bases.contains(name) {
                continue;
            }
            for base in test_class.iter().flat_map(|class| class.bases()) {
                resolver.imported_class(map_subscript(base))?;
            }
            let Some(mut info) = self.class_info(stmt, module_path, resolver) else {
                continue;
            };
            info.test_flag = test_flags.remove(name).or(info.test_flag);
            let info = Rc::new(info);
            local_bases.extend(
                info.base_classes
                    .iter()
                    .flatten()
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
        let is_from_abc = |expr, name| {
            resolver.imported_class(expr).is_ok_and(|class| {
                class.is_some_and(|(module, class)| module == ["abc"] && class == name)
            })
        };
        let (test_flag, members) = class_members(class_def);
        let specs = |decorators| {
            parse_decorators_to_specs(decorators, resolver, Some(class_def.name.as_str()))
        };
        Some(TestClassInfo {
            start: class_def.start(),
            is_abc: class_def
                .bases()
                .iter()
                .any(|base| is_from_abc(base, "ABC"))
                || class_def
                    .keywords()
                    .iter()
                    .any(|keyword| is_from_abc(&keyword.value, "ABCMeta")),
            test_flag,
            // Whether a subclass is a unittest class is not known yet.
            test_methods: class_def
                .body
                .iter()
                .filter_map(Stmt::as_function_def_stmt)
                .filter(|func| {
                    func.name.starts_with("test") || self.config.is_test_function(&func.name)
                })
                .filter(|func| members.get(&func.name.id) != Some(&Member::Other))
                .map(|func| TestMethodInfo {
                    name: func.name.to_string(),
                    method_specs: specs(&func.decorator_list),
                })
                .collect(),
            members,
            class_specs: specs(&class_def.decorator_list),
            base_classes: class_def.bases().iter().map(resolve).collect(),
        })
    }

    /// Collect all tests from a class, including inherited ones
    fn collect_class_tests(
        &mut self,
        class_def: &StmtClassDef,
        info: &TestClassInfo,
        line: usize,
    ) -> CollectionResult<Vec<TestInfo>> {
        let class_name = class_def.name.as_str();

        let ancestors = self.collect_ancestors(info, &mut Vec::new())?;
        // pytest leaves unittest classes to unittest, which ignores the patterns. If it is not known whether
        // the class is one, either rule is enough, so that no test is left out silently.
        let follows_unittest = ancestors.is_unittest || ancestors.has_unknown;
        if !follows_unittest && !self.config.is_test_class(class_name) {
            return Ok(vec![]);
        }
        let classes = std::iter::once(info).chain(ancestors.classes.iter().map(Rc::as_ref));
        // An inherited `__init_subclass__` may set `__test__`, so then only pytest knows its value.
        let set_by_base = ancestors
            .classes
            .iter()
            .any(|class| class.members.contains_key("__init_subclass__"));
        let test_flag = if set_by_base {
            info.test_flag
        } else {
            classes.clone().find_map(|class| class.test_flag)
        };
        if test_flag == Some(false) || !ancestors.has_unknown && is_abstract(classes.clone()) {
            return Ok(vec![]);
        }
        // unittest calls the constructor itself, so pytest collects those classes anyway. A base that is not
        // known may be one, if the class itself has no constructor.
        let constructor = if ancestors.is_unittest {
            None
        } else if ancestors.has_unknown {
            info.constructor()
        } else {
            classes.clone().find_map(TestClassInfo::constructor)
        };
        if let Some(constructor) = constructor {
            // Add warning about skipped class
            let warning = CollectionWarning {
                file_path: self.path.to_string_lossy().into_owned(),
                line,
                message: format!(
                    "cannot collect test class '{class_name}' because it has a {constructor} constructor"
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
            let hidden = class
                .members
                .iter()
                .filter(|(_, member)| **member == Member::Other);
            names.extend(hidden.map(|(name, _)| name.as_str()));
            for method in class.test_methods.iter().rev() {
                let is_test = follows_unittest && method.name.starts_with("test")
                    || !ancestors.is_unittest && self.config.is_test_function(&method.name);
                if is_test && names.insert(method.name.as_str()) {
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
            Err(_) if info.constructor().is_some() => Ok(Ancestors::default()),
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
            let Some(base) = base else {
                ancestors.has_unknown = true;
                continue;
            };
            let Some(base_info) = self.load_base_class(base)? else {
                // Classes outside the project are not read, so unittest's and those built on it
                // (Django, Twisted) are recognized by name.
                let is_unittest = base.class_name.ends_with("TestCase");
                ancestors.is_unittest |= is_unittest;
                ancestors.has_unknown |= !(is_unittest || self.is_builtin_or_stdlib_class(base));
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
            ancestors.has_unknown |= inherited.has_unknown;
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

    fn is_builtin_or_stdlib_class(&self, base: &ResolvedBaseClass) -> bool {
        match base.local_to {
            Some(_) => base.class_name == "object",
            None => self.is_stdlib_module_to_skip(&base.module_path),
        }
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
            Ok(Some(parsed_module)) => {
                // Build resolver for constants in this external module
                let external_resolver = ConstantResolver::from_module_with_imports(
                    &parsed_module.module,
                    module_path,
                    self.module_resolver.clone(),
                    &parsed_module.path,
                );
                self.runtime_parameters |= external_resolver.has_runtime_parameters();
                self.can_skip |= can_skip(&parsed_module.module);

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
            Ok(None) => {}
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

/// The value of `__test__`, and what each name in the class body is bound to in the end.
fn class_members(class_def: &StmtClassDef) -> (Option<bool>, HashMap<Name, Member>) {
    let mut test_flag = None;
    let mut members = HashMap::new();
    for stmt in &class_def.body {
        let (targets, value) = match stmt {
            Stmt::FunctionDef(func) => {
                members.insert(func.name.id.clone(), function_member(func));
                continue;
            }
            Stmt::ClassDef(class) => {
                members.insert(class.name.id.clone(), Member::Other);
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
            if name.id == "__test__" {
                test_flag = Some(can_be_true(value));
            }
            members.insert(name.id.clone(), assigned_member(value));
        }
    }
    if class_def.decorator_list.iter().any(|decorator| {
        UnqualifiedName::from_expr(map_callable(&decorator.expression))
            .is_some_and(|name| name.segments().last() == Some(&"dataclass"))
    }) {
        members.insert(Name::new_static("__init__"), Member::Function);
    }
    (test_flag, members)
}

/// Whether a value of `__test__` lets pytest collect the class. If it is not known here, pytest decides.
fn can_be_true(value: &Expr) -> bool {
    value
        .as_boolean_literal_expr()
        .is_none_or(|flag| flag.value)
}

/// Whether a top-level statement calls `pytest.importorskip`, passes `allow_module_level` to `pytest.skip`
/// or names unittest's `SkipTest`.
fn can_skip(module: &ModModule) -> bool {
    let is_skip = |name: &str| matches!(name, "importorskip" | "SkipTest");
    module
        .body
        .iter()
        .filter(|stmt| !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
        .any(|stmt| {
            any_over_body(std::slice::from_ref(stmt), |expr| match expr {
                Expr::Name(name) => is_skip(&name.id),
                Expr::Attribute(attribute) => is_skip(&attribute.attr),
                Expr::Call(call) => call.arguments.find_keyword("allow_module_level").is_some(),
                _ => false,
            })
        })
}

/// Whether a class, given with its bases in resolution order, leaves an abstract method open.
fn is_abstract<'a>(mut classes: impl Iterator<Item = &'a TestClassInfo> + Clone) -> bool {
    let mut members = HashMap::new();
    for (name, member) in classes.clone().flat_map(|class| &class.members) {
        members.entry(name).or_insert(member);
    }
    classes.any(|class| class.is_abc) && members.values().any(|member| **member == Member::Abstract)
}

/// What a value assigned in a class body is. If it can be a function, an inherited test of that name stays.
fn assigned_member(value: &Expr) -> Member {
    match value {
        Expr::Name(name) if name.id == "NotImplemented" => Member::Other,
        // A bare marker, such as `test_name = pytest.mark.skip(reason="...")`, is not a function.
        Expr::Call(call)
            if call.arguments.args.is_empty()
                && UnqualifiedName::from_expr(&call.func)
                    .is_some_and(|name| matches!(name.segments(), [.., "mark", _])) =>
        {
            Member::Other
        }
        Expr::Call(_) => decorated_member(value),
        Expr::Name(_)
        | Expr::Attribute(_)
        | Expr::BoolOp(_)
        | Expr::If(_)
        | Expr::Lambda(_)
        | Expr::Subscript(_) => Member::Function,
        _ => Member::Other,
    }
}

/// What a function is after its decorators. The largest value counts, as in an abstract property.
fn function_member(func: &StmtFunctionDef) -> Member {
    func.decorator_list
        .iter()
        .map(|decorator| decorated_member(&decorator.expression))
        .max()
        .unwrap_or(Member::Function)
}

/// What a decorator, or a call to it, produces.
fn decorated_member(decorator: &Expr) -> Member {
    let name = UnqualifiedName::from_expr(map_callable(decorator));
    match name.as_ref().map_or(&[][..], UnqualifiedName::segments) {
        // Any name can be a marker, as in `@pytest.mark.property`.
        [.., "mark", _] => Member::Function,
        [.., "fixture" | "property" | "cached_property" | "setter" | "getter" | "deleter"] => {
            Member::Other
        }
        [.., "abstractmethod"] => Member::Abstract,
        _ => Member::Function,
    }
}
