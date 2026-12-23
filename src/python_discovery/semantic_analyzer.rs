//! Semantic analysis for test discovery with import resolution.

use ruff_python_ast::{helpers::map_subscript, Expr, ModModule, Stmt, StmtClassDef};
use ruff_python_parser::parse_module;
use ruff_python_stdlib::sys::is_known_standard_library;
use ruff_text_size::Ranged;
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
    // Local references use the current discovery cache; imported aliases may
    // require loading additional classes from the same module.
    is_local: bool,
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
    has_init: bool,
    test_methods: Vec<TestMethodInfo>,
    base_classes: Vec<ResolvedBaseClass>,
    /// Class-level decorator specs
    class_specs: MethodCasesInfo,
}

impl TestClassInfo {
    /// Another name for a class, which inherits the same tests as an empty subclass.
    fn alias(target: ResolvedBaseClass) -> Self {
        Self {
            has_init: false,
            test_methods: vec![],
            base_classes: vec![target],
            class_specs: Ok(vec![]),
        }
    }
}

/// Enhanced test discovery with semantic analysis
pub(crate) struct SemanticTestDiscovery {
    config: TestDiscoveryConfig,
    /// Cache of test classes by module path and class name
    class_cache: HashMap<(Vec<String>, String), Rc<TestClassInfo>>,
    loaded_modules: HashSet<Vec<String>>,
    /// Warnings collected during discovery
    warnings: Vec<CollectionWarning>,
    /// Current file path for warning generation
    current_file_path: String,
    runtime_parameters: bool,
}

impl SemanticTestDiscovery {
    pub(crate) fn new(config: TestDiscoveryConfig) -> Self {
        Self {
            config,
            class_cache: HashMap::new(),
            loaded_modules: HashSet::new(),
            warnings: Vec::new(),
            current_file_path: String::new(),
            runtime_parameters: false,
        }
    }

    /// Discover tests in a module with full import resolution
    pub(crate) fn discover_tests(
        &mut self,
        path: &Path,
        source: &str,
        module_path: Vec<String>,
        module_resolver: &ModuleResolver,
    ) -> CollectionResult<(Vec<TestInfo>, Vec<CollectionWarning>)> {
        // Store current file path for warning generation
        self.current_file_path = path.to_string_lossy().into_owned();

        // Parse the module
        let parsed = parse_module(source).map_err(|e| {
            CollectionError::ParseError(format!("Failed to parse {}: {:?}", path.display(), e))
        })?;

        let ast_module = parsed.into_syntax();

        // Build constant resolver for this module
        let resolver = ConstantResolver::from_module_with_imports(
            &ast_module,
            &module_path,
            module_resolver.clone(),
            path,
        );

        // First pass: collect test classes
        let classes = self.collect_test_classes(&ast_module, &module_path, &resolver)?;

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
            all_tests.extend(self.collect_class_tests(class_def, &info, module_resolver)?);
        }

        if self.runtime_parameters || resolver.has_runtime_parameters() {
            require_pytest_collection(
                &mut all_tests,
                "runtime fixtures, markers, or pytest_generate_tests",
            );
        }

        Ok((all_tests, std::mem::take(&mut self.warnings)))
    }

    /// Collect test classes in the current module
    fn collect_test_classes<'a>(
        &mut self,
        module: &'a ModModule,
        module_path: &[String],
        resolver: &ConstantResolver,
    ) -> CollectionResult<Vec<(&'a StmtClassDef, Rc<TestClassInfo>)>> {
        let mut classes = Vec::new();
        for stmt in &module.body {
            if let Stmt::ClassDef(class_def) = stmt {
                let class_name = class_def.name.as_str();

                if self.config.is_test_class(class_name) {
                    for base in class_def.bases() {
                        resolver.imported_class(map_subscript(base))?;
                    }
                    let info = Rc::new(self.class_info(class_def, module_path, resolver));
                    self.class_cache.insert(
                        (module_path.to_vec(), class_name.to_string()),
                        Rc::clone(&info),
                    );
                    classes.push((class_def, info));
                }
            }
        }

        Ok(classes)
    }

    fn class_info(
        &self,
        class_def: &StmtClassDef,
        module_path: &[String],
        resolver: &ConstantResolver,
    ) -> TestClassInfo {
        TestClassInfo {
            has_init: class_has_init(class_def),
            test_methods: collect_test_methods(class_def, &self.config, resolver),
            class_specs: parse_decorators_to_specs(
                &class_def.decorator_list,
                resolver,
                Some(class_def.name.as_str()),
            ),
            base_classes: class_def
                .bases()
                .iter()
                .filter_map(|base| Self::resolve_base_class(base, module_path, resolver))
                .collect(),
        }
    }

    /// Collect all tests from a class, including inherited ones
    fn collect_class_tests(
        &mut self,
        class_def: &StmtClassDef,
        info: &TestClassInfo,
        module_resolver: &ModuleResolver,
    ) -> CollectionResult<Vec<TestInfo>> {
        let class_name = class_def.name.as_str();

        let Some(methods) =
            self.collect_class_members(info, module_resolver, &mut HashSet::new())?
        else {
            // Add warning about skipped class
            let warning = CollectionWarning {
                file_path: self.current_file_path.clone(),
                line: class_def.range().start().to_u32() as usize + 1, // Convert 0-based to 1-based
                message: format!(
                    "cannot collect test class '{}' because it has a __init__ constructor",
                    class_name
                ),
                cannot_expand_nodeid: None,
            };
            self.warnings.push(warning);
            return Ok(vec![]);
        };

        Ok(methods
            .into_iter()
            .map(|method| {
                let cases_expansion =
                    combine_and_expand_specs(&info.class_specs, &method.method_specs);
                TestInfo {
                    name: method.name,
                    class_name: Some(class_name.to_string()),
                    cases_expansion,
                }
            })
            .collect())
    }

    /// None means a constructor excludes this class and its descendants from collection.
    fn collect_class_members(
        &mut self,
        info: &TestClassInfo,
        module_resolver: &ModuleResolver,
        visited: &mut HashSet<(Vec<String>, String)>,
    ) -> CollectionResult<Option<Vec<TestMethodInfo>>> {
        if info.has_init {
            return Ok(None);
        }
        let own_names: HashSet<_> = info
            .test_methods
            .iter()
            .map(|method| method.name.as_str())
            .collect();
        let mut methods = Vec::new();
        for base in &info.base_classes {
            let Some(parent) = self.get_base_class_members(base, module_resolver, visited)? else {
                return Ok(None);
            };
            methods.extend(
                parent
                    .into_iter()
                    .filter(|method| !own_names.contains(method.name.as_str())),
            );
        }
        methods.extend(info.test_methods.iter().cloned());
        Ok(Some(methods))
    }

    fn load_base_class(
        &mut self,
        resolved: &ResolvedBaseClass,
        module_resolver: &ModuleResolver,
    ) -> CollectionResult<Option<Rc<TestClassInfo>>> {
        if !resolved.is_local {
            self.ensure_module_loaded(&resolved.module_path, module_resolver)?;
        }
        Ok(self
            .class_cache
            .get(&(resolved.module_path.clone(), resolved.class_name.clone()))
            .cloned())
    }

    /// Get inherited test methods, detecting cycles along the current ancestry path.
    fn get_base_class_members(
        &mut self,
        resolved: &ResolvedBaseClass,
        module_resolver: &ModuleResolver,
        visited: &mut HashSet<(Vec<String>, String)>,
    ) -> CollectionResult<Option<Vec<TestMethodInfo>>> {
        if self.is_stdlib_module_to_skip(&resolved.module_path) {
            return Ok(Some(Vec::new()));
        }

        // Check for cycles
        let key = (resolved.module_path.clone(), resolved.class_name.clone());
        if !visited.insert(key.clone()) {
            // Cycle detected - this is an error condition
            return Err(CollectionError::ParseError(format!(
                "Circular inheritance detected in class hierarchy involving '{}'",
                resolved.class_name
            )));
        }

        let members = match self.load_base_class(resolved, module_resolver)? {
            Some(info) => self.collect_class_members(&info, module_resolver, visited)?,
            None => Some(Vec::new()),
        };

        // Remove from visited after processing to allow sibling branches in diamond
        // inheritance patterns to revisit this class without false cycle detection
        visited.remove(&key);

        Ok(members)
    }

    /// Ensure a module is loaded and its test classes are cached
    fn ensure_module_loaded(
        &mut self,
        module_path: &[String],
        module_resolver: &ModuleResolver,
    ) -> CollectionResult<()> {
        // Check if we've already loaded this module
        if self.loaded_modules.contains(module_path) {
            return Ok(());
        }

        match module_resolver.resolve_and_load(module_path) {
            Ok(parsed_module) => {
                // Build resolver for constants in this external module
                let external_resolver = ConstantResolver::from_module_with_imports(
                    &parsed_module.module,
                    module_path,
                    module_resolver.clone(),
                    &parsed_module.path,
                );
                self.runtime_parameters |= external_resolver.has_runtime_parameters();

                for (name, (target_path, class_name)) in external_resolver.imported_members() {
                    let alias = TestClassInfo::alias(ResolvedBaseClass {
                        module_path: target_path,
                        class_name,
                        is_local: false,
                    });
                    self.class_cache
                        .insert((module_path.to_vec(), name), Rc::new(alias));
                }

                // Extract test class information without storing the module
                for stmt in &parsed_module.module.body {
                    if let Stmt::ClassDef(class_def) = stmt {
                        let class_name = class_def.name.as_str();

                        // Always collect class info for external modules, even if they don't match test patterns
                        // They might be used as base classes
                        let info = self.class_info(class_def, module_path, &external_resolver);

                        self.class_cache.insert(
                            (module_path.to_vec(), class_name.to_string()),
                            Rc::new(info),
                        );
                    }
                }
            }
            // External or unresolvable modules are marked as attempted below.
            Err(CollectionError::ImportError(_)) => {}
            // Python can still import a module in another encoding, so its subclasses keep their own tests.
            Err(CollectionError::IoError(error)) => self.warnings.push(CollectionWarning {
                file_path: self.current_file_path.clone(),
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
        current_module_path: &[String],
        resolver: &ConstantResolver,
    ) -> Option<ResolvedBaseClass> {
        let base = map_subscript(base_expr);
        if let Some((module_path, class_name)) = resolver.imported_class(base).ok()? {
            return Some(ResolvedBaseClass {
                module_path,
                class_name,
                is_local: false,
            });
        }
        let Expr::Name(name) = base else {
            return None;
        };
        Some(ResolvedBaseClass {
            module_path: current_module_path.to_vec(),
            class_name: name.id.to_string(),
            is_local: true,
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
