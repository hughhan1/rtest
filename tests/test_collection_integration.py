"""Integration tests for test collection functionality."""

import os
import tempfile
import textwrap
import unittest
from pathlib import Path

from test_helpers import (
    assert_patterns_not_found,
    assert_tests_found,
    create_test_project,
    extract_test_lines,
    run_collection,
)

from rtest._rtest import run_tests
from rtest.exit_code import ExitCodeValues


class TestCollectionIntegration(unittest.TestCase):
    """Test that Rust-based collection finds all expected tests."""

    def test_collection_finds_all_tests(self) -> None:
        """Test that collection finds all expected test patterns."""
        files = {
            "test_sample.py": textwrap.dedent("""
                def test_simple_function():
                    assert 1 + 1 == 2

                def test_another_function():
                    assert "hello".upper() == "HELLO"

                def helper_method():
                    return "not a test"

                class TestExampleClass:
                    def test_method_one(self):
                        assert True

                    def test_method_two(self):
                        assert len([1, 2, 3]) == 3

                def not_a_test():
                    return False

                class UtilityClass:
                    def test_ignored(self):
                        pass
            """),
            "test_math.py": textwrap.dedent("""
                def test_math_operations():
                    assert 2 * 3 == 6

                class TestCalculator:
                    def test_addition(self):
                        assert 5 + 3 == 8

                    def test_subtraction(self):
                        assert 10 - 4 == 6
            """),
            "tests/nested/test_123.py": "def test_123_with_numbers(): pass\n",
            "src/tests/test_src.py": "def test_src(): pass\n",
            "conftest.py": "def test_ignored(): pass\n",
            "README.md": "not Python",
            "utils.py": textwrap.dedent("""
                def utility_function():
                    return "utility"

                def test_in_non_test_file():
                    # This should not be collected
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            # Check for expected test patterns
            expected_patterns = [
                "test_sample.py::test_simple_function",
                "test_sample.py::test_another_function",
                "test_sample.py::TestExampleClass::test_method_one",
                "test_sample.py::TestExampleClass::test_method_two",
                "test_math.py::test_math_operations",
                "test_math.py::TestCalculator::test_addition",
                "test_math.py::TestCalculator::test_subtraction",
                "tests/nested/test_123.py::test_123_with_numbers",
                "src/tests/test_src.py::test_src",
            ]

            assert result.returncode == ExitCodeValues.OK
            actual = [node.replace("\\", "/") for node in extract_test_lines(result.output_lines)]
            assert sorted(actual) == sorted(expected_patterns)

    def test_collection_visits_directory_entries_in_name_order(self) -> None:
        names = ["test_zeta.py", "test_alpha.py", "test_mid.py", "test_beta.py", "test_omega.py", "test_gamma.py"]
        with create_test_project({name: "def test_one(): pass\n" for name in names}) as project_path:
            result = run_collection(project_path)

            self.assertEqual(extract_test_lines(result.output_lines), [f"{name}::test_one" for name in sorted(names)])

    def test_collection_with_no_tests(self) -> None:
        """Test collection with no test files."""
        with tempfile.TemporaryDirectory() as temp_dir:
            project_path = Path(temp_dir)

            # Create a non-test Python file
            regular_content = textwrap.dedent("""
                def regular_function():
                    return "hello"

                class RegularClass:
                    def method(self):
                        pass
            """)
            (project_path / "regular.py").write_text(regular_content)

            assert run_tests([str(project_path)]) == ExitCodeValues.OK

    def test_collection_with_syntax_errors(self) -> None:
        """Every malformed file is reported and the valid files are still collected."""
        malformed = {
            "test_assert_empty.py": "assert",
            "test_if_missing.py": "if : ...\n    pass",
            "test_while_missing.py": "while : ...\n    pass",
        }
        with create_test_project({**malformed, "test_valid.py": "def test_valid(): pass\n"}) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, ExitCodeValues.TESTS_FAILED)
            self.assertEqual(extract_test_lines(result.output_lines), ["test_valid.py::test_valid"])
            self.assertIn("collected 1 item / 3 errors", result.output)
            self.assertEqual(result.output.count("Failed to parse"), 3)
            for name in malformed:
                self.assertIn(f"ERROR collecting {name}", result.output)

            assert run_tests([str(project_path)]) == ExitCodeValues.TESTS_FAILED

    def test_diamond_inheritance(self) -> None:
        """Test diamond inheritance pattern."""
        files = {
            "test_diamond_base.py": textwrap.dedent("""
                class TestDiamondBase:
                    def test_base_method(self):
                        assert True
            """),
            "test_diamond_middle.py": textwrap.dedent("""
                from test_diamond_base import TestDiamondBase

                class TestDiamondLeft(TestDiamondBase):
                    def test_left_method(self):
                        assert True

                class TestDiamondRight(TestDiamondBase):
                    def test_right_method(self):
                        assert True
            """),
            "test_diamond_bottom.py": textwrap.dedent("""
                from test_diamond_middle import TestDiamondLeft, TestDiamondRight

                class TestDiamondBottom(TestDiamondLeft, TestDiamondRight):
                    def test_bottom_method(self):
                        assert True
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            expected_patterns = [
                # Base class
                "test_diamond_base.py::TestDiamondBase::test_base_method",
                # Left branch
                "test_diamond_middle.py::TestDiamondLeft::test_base_method",
                "test_diamond_middle.py::TestDiamondLeft::test_left_method",
                # Right branch
                "test_diamond_middle.py::TestDiamondRight::test_base_method",
                "test_diamond_middle.py::TestDiamondRight::test_right_method",
                # Bottom (diamond point) - should have base, left, right, and own
                "test_diamond_bottom.py::TestDiamondBottom::test_base_method",
                "test_diamond_bottom.py::TestDiamondBottom::test_left_method",
                "test_diamond_bottom.py::TestDiamondBottom::test_right_method",
                "test_diamond_bottom.py::TestDiamondBottom::test_bottom_method",
            ]

            self.assertEqual(sorted(extract_test_lines(result.output_lines)), sorted(expected_patterns))

    def test_mixed_local_and_imported_inheritance(self) -> None:
        """Test mixing local and imported base classes."""
        files = {
            "test_imported_base.py": textwrap.dedent("""
                class TestImportedBase:
                    def test_imported_method(self):
                        assert True
            """),
            "test_mixed.py": textwrap.dedent("""
                from test_imported_base import TestImportedBase

                class TestLocalBase:
                    def test_local_method(self):
                        assert True

                class TestMixed(TestLocalBase, TestImportedBase):
                    def test_mixed_method(self):
                        assert True
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            expected_patterns = [
                # Imported base
                "test_imported_base.py::TestImportedBase::test_imported_method",
                # Local base
                "test_mixed.py::TestLocalBase::test_local_method",
                # Mixed class should have both local and imported methods
                "test_mixed.py::TestMixed::test_local_method",
                "test_mixed.py::TestMixed::test_imported_method",
                "test_mixed.py::TestMixed::test_mixed_method",
            ]

            assert_tests_found(result.output_lines, expected_patterns)

    def test_relative_import_multi_level(self) -> None:
        """Test multi-level relative imports."""
        files = {
            "package/__init__.py": "",
            "package/test_base.py": textwrap.dedent("""
                class TestBase:
                    def test_base_method(self):
                        assert True
            """),
            "package/level1/__init__.py": "",
            "package/level1/test_intermediate.py": textwrap.dedent("""
                from ..test_base import TestBase

                class TestIntermediate(TestBase):
                    def test_intermediate_method(self):
                        assert True
            """),
            "package/level1/level2/__init__.py": "",
            "package/level1/level2/test_derived.py": textwrap.dedent("""
                from ...test_base import TestBase
                from ..test_intermediate import TestIntermediate

                class TestDerivedFromBase(TestBase):
                    def test_derived_base_method(self):
                        assert True

                class TestDerivedFromIntermediate(TestIntermediate):
                    def test_derived_intermediate_method(self):
                        assert True
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            expected_patterns = [
                # Base class from test_base.py
                f"{Path('package/test_base.py')}::TestBase::test_base_method",
                # Intermediate class from test_intermediate.py
                f"{Path('package/level1/test_intermediate.py')}::TestIntermediate::test_base_method",
                f"{Path('package/level1/test_intermediate.py')}::TestIntermediate::test_intermediate_method",
                # Derived from base
                f"{Path('package/level1/level2/test_derived.py')}::TestDerivedFromBase::test_base_method",
                f"{Path('package/level1/level2/test_derived.py')}::TestDerivedFromBase::test_derived_base_method",
                # Derived from intermediate
                f"{Path('package/level1/level2/test_derived.py')}::TestDerivedFromIntermediate::test_base_method",
                f"{Path('package/level1/level2/test_derived.py')}::TestDerivedFromIntermediate::test_intermediate_method",
                f"{Path('package/level1/level2/test_derived.py')}::TestDerivedFromIntermediate::test_derived_intermediate_method",
            ]

            assert_tests_found(result.output_lines, expected_patterns)

    def test_relative_import_beyond_top_level(self) -> None:
        """Test that relative imports beyond top-level package fail."""
        source = textwrap.dedent("""
            from {dots} import base

            class TestBeyond(base.TestBase):
                def test_method(self):
                    assert True
        """)
        rows = [
            ({"test_beyond.py": source.format(dots="..")}, "(level 2 from depth 1)"),
            (
                {"package/__init__.py": "", "package/test_beyond.py": source.format(dots="...")},
                "(level 3 from depth 2)",
            ),
        ]

        for files, position in rows:
            with create_test_project(files) as project_path:
                result = run_collection(project_path)

                self.assertNotEqual(result.returncode, 0, "Test collection should fail for beyond-top-level import")
                self.assertIn(
                    f"ImportError: Attempted relative import beyond top-level package {position}", result.output
                )

    def test_inheritance_with_init_in_chain(self) -> None:
        """Test that __init__ in any parent class skips the entire chain."""
        files = {
            "test_init_chain.py": textwrap.dedent("""
                class TestGrandparent:
                    def test_grandparent_method(self):
                        assert True

                class TestParentWithInit(TestGrandparent):
                    def __init__(self):
                        pass

                    def test_parent_method(self):
                        assert True

                class TestChild(TestParentWithInit):
                    def test_child_method(self):
                        assert True

                class TestGrandchild(TestChild):
                    def test_grandchild_method(self):
                        assert True
            """)
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            # Only TestGrandparent should be collected
            # All others should be skipped due to __init__ in the inheritance chain
            expected_patterns = ["test_init_chain.py::TestGrandparent::test_grandparent_method"]

            assert_tests_found(result.output_lines, expected_patterns)

            # Should NOT find these test identifiers
            patterns_to_not_find = [
                "test_init_chain.py::TestParentWithInit::test_parent_method",
                "test_init_chain.py::TestChild::test_child_method",
                "test_init_chain.py::TestGrandchild::test_grandchild_method",
            ]
            assert_patterns_not_found(result.output, patterns_to_not_find)

            self.assertIn("collected 1 item", result.output)

    def test_collection_warnings_for_init_classes(self) -> None:
        """Test that warnings are emitted for classes with __init__ constructors."""
        files = {
            "test_warnings.py": textwrap.dedent("""
                class TestWithInit:
                    def __init__(self):
                        pass

                    def test_should_be_skipped(self):
                        assert True

                class TestWithoutInit:
                    def test_should_be_collected(self):
                        assert True

                class TestBaseWithInit:
                    def __init__(self):
                        pass

                    def test_base_method(self):
                        assert True

                class TestDerivedFromInit(TestBaseWithInit):
                    def test_derived_method(self):
                        assert True
            """)
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            output = result.stdout + result.stderr

            # Should collect only TestWithoutInit
            self.assertIn("test_warnings.py::TestWithoutInit::test_should_be_collected", result.output)
            self.assertIn("collected 1 item", result.output)

            # Should emit warnings for both classes with __init__
            self.assertIn("RtestCollectionWarning: cannot collect test class 'TestWithInit'", result.output)
            self.assertIn("RtestCollectionWarning: cannot collect test class 'TestBaseWithInit'", result.output)
            self.assertIn("RtestCollectionWarning: cannot collect test class 'TestDerivedFromInit'", result.output)

            # Should show file and line numbers for all three classes
            self.assertIn("test_warnings.py:", result.output)  # All should have file paths
            warning_lines = [line for line in output.split("\n") if "RtestCollectionWarning" in line]
            self.assertEqual(len(warning_lines), 3)  # Should have exactly 3 warnings

    def test_circular_inheritance(self) -> None:
        """Test that collection detects and reports circular inheritance as an error."""
        same_module = {
            "test_circular.py": textwrap.dedent("""
                # Forward reference to TestB
                class TestA(TestB):  # type: ignore
                    def test_a_method(self):
                        assert True

                class TestB(TestA):
                    def test_b_method(self):
                        assert True
            """),
        }

        cross_module = {
            "test_circular_a.py": textwrap.dedent("""
                from test_circular_b import TestB

                class TestA(TestB):
                    def test_a_method(self):
                        assert True
            """),
            "test_circular_b.py": textwrap.dedent("""
                from test_circular_a import TestA

                class TestB(TestA):
                    def test_b_method(self):
                        assert True
            """),
        }

        for files in (same_module, cross_module):
            with create_test_project(files) as project_path:
                result = run_collection(project_path)

                self.assertNotEqual(result.returncode, 0, f"Cycle should fail collection: {list(files)}")
                self.assertIn("Circular inheritance detected", result.output)

    def test_circular_inheritance_with_init(self) -> None:
        """Test circular inheritance where one class has __init__."""
        files = {
            "test_circular_init.py": textwrap.dedent("""
                class TestA(TestB):  # type: ignore
                    def __init__(self):
                        pass

                    def test_a_method(self):
                        assert True

                class TestB(TestA):
                    def test_b_method(self):
                        assert True
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            # Both classes should be skipped due to circular inheritance with __init__
            patterns_to_not_find = [
                "test_circular_init.py::TestA::test_a_method",
                "test_circular_init.py::TestB::test_b_method",
            ]
            assert_patterns_not_found(result.output, patterns_to_not_find)
            # Check that no tests were collected
            self.assertIn("No tests collected", result.output)

    def test_pythonpath_multiple_directories(self) -> None:
        """Test that multiple directories in PYTHONPATH are searched in order."""
        # Create two external directories
        with tempfile.TemporaryDirectory() as external_dir1, tempfile.TemporaryDirectory() as external_dir2:
            # Create same module name in both directories with different content
            module1_content = textwrap.dedent("""
                class TestPriority:
                    def test_from_first_dir(self):
                        assert True
            """)
            (Path(external_dir1) / "priority_module.py").write_text(module1_content)

            module2_content = textwrap.dedent("""
                class TestPriority:
                    def test_from_second_dir(self):
                        assert True
            """)
            (Path(external_dir2) / "priority_module.py").write_text(module2_content)

            # Create test file
            files = {
                "test_priority.py": textwrap.dedent("""
                    from priority_module import TestPriority

                    class TestPriorityChild(TestPriority):
                        def test_child_method(self):
                            assert True
                """)
            }

            with create_test_project(files) as project_path:
                # Set PYTHONPATH with dir1 first (should take precedence)
                env = os.environ.copy()
                env["PYTHONPATH"] = f"{external_dir1}{os.pathsep}{external_dir2}"

                result = run_collection(project_path, env=env)

                self.assertEqual(result.returncode, 0)

                # Should use the module from the first directory
                self.assertIn("test_priority.py::TestPriorityChild::test_from_first_dir", result.output)
                self.assertNotIn("test_from_second_dir", result.output)
                self.assertIn("test_priority.py::TestPriorityChild::test_child_method", result.output)

    def test_module_resolution_with_nested_directories(self) -> None:
        """Test that module resolution uses session root for imports from nested directories."""
        with tempfile.TemporaryDirectory() as temp_dir:
            project_path = Path(temp_dir)
            subdir_path = project_path / "tests" / "unit"
            subdir_path.mkdir(parents=True)

            # Create a base test module in project root
            base_content = textwrap.dedent("""
                class TestBase:
                    def test_base_method(self):
                        assert True
            """)
            (project_path / "test_base.py").write_text(base_content)

            # Create a test file in nested directory that imports from root
            nested_content = textwrap.dedent("""
                from test_base import TestBase

                class TestNested(TestBase):
                    def test_nested_method(self):
                        assert True
            """)
            (subdir_path / "test_nested.py").write_text(nested_content)

            # Run collection from project root
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0)
            # Should find both the base test and the nested test with inheritance
            self.assertIn("test_base.py::TestBase::test_base_method", result.output)

            # Use platform-agnostic path construction
            nested_test_path = str(Path("tests", "unit", "test_nested.py"))
            self.assertIn(f"{nested_test_path}::TestNested::test_base_method", result.output)
            self.assertIn(f"{nested_test_path}::TestNested::test_nested_method", result.output)

    def test_lazy_collection_parses_only_given_paths(self) -> None:
        """Only the given paths should be parsed, so syntax errors in other files don't fail collection."""
        files = {
            "test_first.py": "def test_first(): pass",
            "test_second.py": "def test_second(): pass",
            "test_broken.py": "def broken(:",  # Syntax error
            "subdir/test_subdir.py": "def test_in_subdir(): pass",
            "other/test_broken.py": "def broken(:",  # Syntax error
        }
        first = "test_first.py::test_first"
        second = "test_second.py::test_second"
        in_subdir = "subdir/test_subdir.py::test_in_subdir"

        with create_test_project(files) as project_path:
            # An absolute path only becomes root-relative if it is spelled like the resolved working directory
            root = project_path.resolve()
            rows = [
                (["test_first.py"], [first]),
                (["subdir/"], [in_subdir]),
                (["test_first.py", "test_second.py"], [first, second]),
                (["test_first.py", "subdir/"], [first, in_subdir]),
                ([str(root / "test_first.py")], [first]),
            ]
            for paths, expected in rows:
                result = run_collection(root, paths=paths)

                self.assertEqual(result.returncode, 0, f"{paths}: {result.output}")
                actual = [node.replace("\\", "/") for node in extract_test_lines(result.output_lines)]
                self.assertEqual(actual, expected, f"Collected from {paths}")

    def test_lazy_collection_nonexistent_path_fails(self) -> None:
        """Nonexistent path should fail with error and USAGE_ERROR exit code."""
        files = {
            "test_exists.py": "def test_exists(): pass",
            "subdir/test_subdir.py": "def test_in_subdir(): pass",
        }

        with create_test_project(files) as project_path:
            # Single nonexistent file
            result = run_collection(project_path, paths=["nonexistent.py"])
            self.assertEqual(result.returncode, ExitCodeValues.USAGE_ERROR)
            self.assertIn("ERROR: file or directory not found:", result.stderr)
            self.assertIn("nonexistent.py", result.output)

            # Valid file + nonexistent file should still fail
            result = run_collection(project_path, paths=["test_exists.py", "nonexistent.py"])
            self.assertEqual(result.returncode, ExitCodeValues.USAGE_ERROR)
            self.assertIn("nonexistent.py", result.output)
            # Should NOT collect from valid file
            self.assertNotIn("collected", result.output)

            # Nonexistent directory
            result = run_collection(project_path, paths=["missing_dir/"])
            self.assertEqual(result.returncode, ExitCodeValues.USAGE_ERROR)
            self.assertIn("missing_dir", result.output)

    def test_generic_base_class_inheritance(self) -> None:
        """Test that collection handles generic base classes with type parameters (issue #120)."""
        files = {
            "test_generic.py": textwrap.dedent("""
                from typing import Generic, TypeVar

                T = TypeVar("T")

                class TestGenericBase(Generic[T]):
                    def test_base_method(self):
                        assert True

                class MyClass:
                    pass

                class TestDerived(TestGenericBase[MyClass]):
                    def test_derived_method(self):
                        assert True
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            expected_patterns = [
                # TestGenericBase tests
                "test_generic.py::TestGenericBase::test_base_method",
                # TestDerived should have inherited + own methods
                "test_generic.py::TestDerived::test_base_method",
                "test_generic.py::TestDerived::test_derived_method",
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 3 items", result.output)

    def test_cases_constants_keep_source_path_ids(self) -> None:
        """Test that @cases names each constant by the path used to reference it."""
        files = {
            "config.py": textwrap.dedent("""
                class Shared:
                    MAX_SIZE = 100
            """),
            "test_constants.py": textwrap.dedent("""
                from enum import Enum
                import rtest
                from config import Shared

                class Color(Enum):
                    RED = 1
                    GREEN = 2

                class Config:
                    MAX_SIZE = 100

                class Outer:
                    class Inner:
                        VALUE = 1

                TEST_DATA = [10, 20]

                @rtest.mark.cases("color", [Color.RED, Color.GREEN])
                def test_enum(color): pass

                @rtest.mark.cases("size", [Config.MAX_SIZE])
                def test_class_constant(size): pass

                @rtest.mark.cases("value", TEST_DATA)
                def test_module_constant(value): pass

                @rtest.mark.cases("value", [Outer.Inner.VALUE])
                def test_nested_constant(value): pass

                @rtest.mark.cases("size", [Shared.MAX_SIZE])
                def test_imported_constant(size): pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            expected = [
                "test_constants.py::test_enum[Color.RED]",
                "test_constants.py::test_enum[Color.GREEN]",
                "test_constants.py::test_class_constant[Config.MAX_SIZE]",
                "test_constants.py::test_module_constant[TEST_DATA[10]]",
                "test_constants.py::test_module_constant[TEST_DATA[20]]",
                "test_constants.py::test_nested_constant[Outer.Inner.VALUE]",
                "test_constants.py::test_imported_constant[Shared.MAX_SIZE]",
            ]
            self.assertEqual(extract_test_lines(result.output_lines), expected)

    def test_class_level_parametrize(self) -> None:
        """Test that class-level @pytest.mark.parametrize is expanded to all methods (issue #133)."""
        files = {
            "test_class_parametrize.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("x", [True, False])
                class TestClassLevel:
                    def test_foo(self, x):
                        pass

                    def test_bar(self, x):
                        pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # Class parametrize should expand to all methods
            expected_patterns = [
                "test_class_parametrize.py::TestClassLevel::test_foo[True]",
                "test_class_parametrize.py::TestClassLevel::test_foo[False]",
                "test_class_parametrize.py::TestClassLevel::test_bar[True]",
                "test_class_parametrize.py::TestClassLevel::test_bar[False]",
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 4 items", result.output)

    def test_multiple_class_level_parametrize(self) -> None:
        """Test multiple stacked class-level parametrize decorators."""
        files = {
            "test_multi_class.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("a", [1, 2])
                @pytest.mark.parametrize("b", [3, 4])
                class TestMultipleClassLevel:
                    def test_multi(self, a, b):
                        pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # Should produce cartesian product of both class decorators
            expected_patterns = [
                "test_multi_class.py::TestMultipleClassLevel::test_multi[3-1]",
                "test_multi_class.py::TestMultipleClassLevel::test_multi[3-2]",
                "test_multi_class.py::TestMultipleClassLevel::test_multi[4-1]",
                "test_multi_class.py::TestMultipleClassLevel::test_multi[4-2]",
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 4 items", result.output)

    def test_inherited_method_with_class_parametrize(self) -> None:
        """Test that inherited methods get the child class's @parametrize decorator."""
        files = {
            "test_inherit.py": textwrap.dedent("""
                import pytest

                class TestParent:
                    def test_inherited(self, x):
                        pass

                @pytest.mark.parametrize("x", [1, 2])
                class TestChild(TestParent):
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # Inherited method should get the child class's parametrize
            expected_patterns = [
                "test_inherit.py::TestParent::test_inherited",  # Parent: no parametrize
                "test_inherit.py::TestChild::test_inherited[1]",  # Child: parametrized
                "test_inherit.py::TestChild::test_inherited[2]",
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 3 items", result.output)

    def test_literal_case_ids_and_duplicates(self) -> None:
        values = ["same", "same", "\x00", "\n", "\t", "\r", "☃", "𝄞", "\\", 2**80, True, None]
        files = {
            "test_ids.py": (f"import rtest\n@rtest.mark.cases('value', {values!a})\ndef test_value(value): pass\n"),
        }
        with create_test_project(files) as project_path:
            result = run_collection(project_path)
            self.assertEqual(result.returncode, 0, result.output)
            self.assertEqual(
                extract_test_lines(result.output_lines),
                [
                    f"test_ids.py::test_value[{case_id}]"
                    for case_id in [
                        "same",
                        "same_1",
                        "\\x00",
                        "\\n",
                        "\\t",
                        "\\r",
                        "\\u2603",
                        "\\U0001d11e",
                        "\\\\",
                        str(2**80),
                        "True",
                        "None",
                    ]
                ],
            )

    def test_parametrize_unicode_escape_ids(self) -> None:
        """Test that unicode escape sequences in parametrize generate correct IDs (issue #124)."""
        files = {
            "test_unicode.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("test_value,expected", [
                    (True, '"\\\\u2603"'),
                    (False, '"\\u2603"'),
                ])
                def test_json_as_unicode(test_value, expected):
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # Should escape backslashes and unicode chars to match pytest's behavior
            expected_patterns = [
                'test_unicode.py::test_json_as_unicode[True-"\\\\u2603"]',
                'test_unicode.py::test_json_as_unicode[False-"\\u2603"]',
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 2 items", result.output)

    def test_parametrize_with_nested_dicts(self) -> None:
        """Test that @parametrize with nested dicts generates positional IDs (issue #134)."""
        files = {
            "test_dict_params.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("config", [
                    {"nested": {"key": 1}},
                    {"nested": {"key": 2}},
                ])
                def test_with_nested_dict(config):
                    assert "nested" in config
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # Should generate positional IDs like config0, config1
            expected_patterns = [
                "test_dict_params.py::test_with_nested_dict[config0]",
                "test_dict_params.py::test_with_nested_dict[config1]",
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 2 items", result.output)

    def test_parametrize_with_set_literal(self) -> None:
        """Test that @parametrize with set literals generates positional IDs."""
        files = {
            "test_set_params.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("items", [{1, 2}, {3, 4, 5}])
                def test_with_set(items):
                    assert len(items) >= 2
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            expected_patterns = [
                "test_set_params.py::test_with_set[items0]",
                "test_set_params.py::test_with_set[items1]",
            ]

            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 2 items", result.output)

    def test_parametrize_nested_list_uses_argname_ids(self) -> None:
        """A list used as one parameter is opaque to pytest (`argnameN`), not its contents."""
        files = {
            "test_nested_list.py": textwrap.dedent("""
                import pytest
                from enum import Enum

                class Color(Enum):
                    RED = 1

                @pytest.mark.parametrize(
                    "activity_types, num, queried",
                    [
                        ([Color.RED], 2, 2),
                        ([Color.RED, Color.RED], 3, 3),
                    ],
                )
                def test_query(activity_types, num, queried):
                    pass

                @pytest.mark.parametrize(
                    "offset, limit, expected",
                    [(100, 25, (0, 100, 25, False, None))],
                )
                def test_tuple_expected(offset, limit, expected):
                    pass

                @pytest.mark.parametrize("items", [[1, 2], [3, 4]])
                def test_list_value(items):
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            assert_tests_found(
                result.output_lines,
                [
                    "test_nested_list.py::test_query[activity_types0-2-2]",
                    "test_nested_list.py::test_query[activity_types1-3-3]",
                    "test_nested_list.py::test_tuple_expected[100-25-expected0]",
                    "test_nested_list.py::test_list_value[items0]",
                    "test_nested_list.py::test_list_value[items1]",
                ],
            )
            self.assertNotIn("Color.RED", result.output)
            self.assertIn("collected 5 items", result.output)

    def test_parametrize_imported_module_constants(self) -> None:
        """Imported constants follow package precedence without executing Python."""
        files = {
            "constants.py": "DATA = [9]\n",
            "values.py": "DATA = [9]\n",
            "constants/__init__.py": "from .values import DATA\n",
            "constants/values.py": textwrap.dedent("""
                DATA = [1, 2, 3]
                raise RuntimeError("Collection must not execute imported modules")
            """),
            "test_imported.py": textwrap.dedent("""
                import pytest
                from constants import DATA

                @pytest.mark.parametrize("value", DATA)
                def test_imported(value):
                    assert value in [1, 2, 3]

                raise RuntimeError("Collection must not execute test modules")
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            expected_patterns = [
                "test_imported.py::test_imported[1]",
                "test_imported.py::test_imported[2]",
                "test_imported.py::test_imported[3]",
            ]
            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 3 items", result.output)

    def test_parametrize_imported_enum_and_string_values(self) -> None:
        """Imported enums keep Color.RED IDs; inherited string members use the runtime value."""
        files = {
            "status_types.py": textwrap.dedent("""
                import enum as en

                class Color(en.Enum):
                    RED = 1
                    GREEN = 2

                class BaseRole:
                    READER = "reader"

                class Role(BaseRole):
                    ADMIN = "admin"

                class Left(BaseRole): pass
                class Right(BaseRole): READER = "editor"
                class Diamond(Left, Right): pass
            """),
            "test_imported_attrs.py": textwrap.dedent("""
                import pytest
                from status_types import Color, Role, Diamond

                @pytest.mark.parametrize("color", [Color.RED, Color.GREEN])
                def test_color(color):
                    pass

                @pytest.mark.parametrize("role", [Role.ADMIN, Role.READER])
                def test_role(role):
                    pass

                @pytest.mark.parametrize("role", [Diamond.READER])
                def test_diamond(role): pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            expected_patterns = [
                "test_imported_attrs.py::test_color[Color.RED]",
                "test_imported_attrs.py::test_color[Color.GREEN]",
                "test_imported_attrs.py::test_role[admin]",
                "test_imported_attrs.py::test_role[reader]",
                "test_imported_attrs.py::test_diamond",
            ]
            self.assertEqual(extract_test_lines(result.output_lines), expected_patterns)
            self.assertIn(
                "Cannot statically expand test cases for 'test_imported_attrs.py::test_diamond':", result.output
            )

    def test_parametrize_named_enum_list_uses_enum_ids(self) -> None:
        """Named lists of enum members keep Color.RED IDs, matching pytest str(member)."""
        files = {
            "test_named_enums.py": textwrap.dedent("""
                import pytest
                from enum import Enum

                class Color(Enum):
                    RED = 1
                    GREEN = 2

                COLORS = [Color.RED, Color.GREEN]

                @pytest.mark.parametrize("color", COLORS)
                def test_color(color):
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            assert_tests_found(
                result.output_lines,
                [
                    "test_named_enums.py::test_color[Color.RED]",
                    "test_named_enums.py::test_color[Color.GREEN]",
                ],
            )
            self.assertIn("collected 2 items", result.output)

    def test_parametrize_unresolved_name_is_unexpanded(self) -> None:
        """Unresolved names fall back to the base test name with a warning."""
        files = {
            "test_unresolved.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("value", [UNKNOWN])
                def test_unknown(value):
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            assert_tests_found(result.output_lines, ["test_unresolved.py::test_unknown"])
            self.assertNotIn("test_unknown[value0]", result.output)
            self.assertIn("Cannot statically expand", result.output)
            self.assertIn("collected 1 item", result.output)

    def test_parametrize_int_binop_and_lambda_match_pytest(self) -> None:
        """Integer ops fold to pytest IDs; lambdas use __name__ (`<lambda>`)."""
        files = {
            "test_ops.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("seconds", [360 * 60, 1 << 31])
                def test_seconds(seconds):
                    pass

                @pytest.mark.parametrize("elements, predicate, result", [
                    ([1], lambda x: x == 1, 1),
                ])
                def test_first(elements, predicate, result):
                    pass

                @pytest.mark.parametrize("value", [3 // -2, 3 // 2])
                def test_floor(value): pass

                @pytest.mark.parametrize("value", [3 % -2, 3 % 2])
                def test_remainder(value): pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            self.assertEqual(
                extract_test_lines(result.output_lines),
                [
                    "test_ops.py::test_seconds[21600]",
                    "test_ops.py::test_seconds[2147483648]",
                    "test_ops.py::test_first[elements0-<lambda>-1]",
                    "test_ops.py::test_floor",
                    "test_ops.py::test_remainder",
                ],
            )
            for name in ("test_floor", "test_remainder"):
                self.assertIn(f"Cannot statically expand test cases for 'test_ops.py::{name}':", result.output)

    def test_parametrize_float_and_empty_string_match_pytest(self) -> None:
        """Python str(0.0) is 0.0; empty string IDs are empty, not first_name0."""
        floats = [1e-6, 1e-5, 1e-4, 1e15, 1e16, 1e20, -0.0, 0.9999999999999999, 1053923050111846.2]
        files = {
            "test_ids.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("rate", [0.0, 1.0])
                def test_rate(rate):
                    pass

                @pytest.mark.parametrize("value", FLOAT_VALUES)
                def test_scientific(value): pass

                @pytest.mark.parametrize("first_name", ["", "bob"])
                def test_name(first_name):
                    pass

                @pytest.mark.parametrize("memo", ["Ñoño"])
                def test_memo(memo):
                    pass
            """).replace("FLOAT_VALUES", repr(floats)),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            self.assertEqual(
                extract_test_lines(result.output_lines),
                [
                    "test_ids.py::test_rate[0.0]",
                    "test_ids.py::test_rate[1.0]",
                    *[f"test_ids.py::test_scientific[{value}]" for value in floats],
                    "test_ids.py::test_name[]",
                    "test_ids.py::test_name[bob]",
                    r"test_ids.py::test_memo[\xd1o\xf1o]",
                ],
            )

    def test_parametrize_bytes_and_single_argument_rows(self) -> None:
        """Bytes expand literally; scalar containers and unpacked rows use distinct IDs."""
        files = {
            "test_more_ids.py": textwrap.dedent("""
                import pytest

                @pytest.mark.parametrize("csv_content", [b"id,amount\\n1,100"])
                def test_csv(csv_content):
                    pass

                @pytest.mark.parametrize(("admin_action",), [["deactivate"], ("delete",)])
                def test_action(admin_action):
                    pass

                @pytest.mark.parametrize("evaluate_all", [(True,), (False,)])
                def test_flag(evaluate_all):
                    pass

                @pytest.mark.parametrize("sids", [[], ["WFLD-missing"]])
                def test_sids(sids):
                    pass

            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            self.assertEqual(
                extract_test_lines(result.output_lines),
                [
                    r"test_more_ids.py::test_csv[id,amount\n1,100]",
                    "test_more_ids.py::test_action[deactivate]",
                    "test_more_ids.py::test_action[delete]",
                    "test_more_ids.py::test_flag[evaluate_all0]",
                    "test_more_ids.py::test_flag[evaluate_all1]",
                    "test_more_ids.py::test_sids[sids0]",
                    "test_more_ids.py::test_sids[sids1]",
                ],
            )

    def test_mark_parametrize_and_pytest_param_ids(self) -> None:
        """Pytest aliases, explicit ID sequences, and param IDs produce selectable node IDs."""
        files = {
            "test_mark_param.py": textwrap.dedent("""
                import pytest as pt
                from pytest import mark, param

                CASE_ID = "one"

                @mark.parametrize("x", [param(1, id=CASE_ID), param(2, id="two")])
                def test_with_param(x):
                    pass

                @pt.mark.parametrize("x", [pt.param(10, id="ten"), pt.param(20, id=None)])
                def test_mixed(x):
                    pass

                @pt.mark.parametrize("x", [1, 2], ids=("one", "two"))
                def test_ids(x):
                    pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            expected_patterns = [
                "test_mark_param.py::test_with_param[one]",
                "test_mark_param.py::test_with_param[two]",
                "test_mark_param.py::test_mixed[ten]",
                "test_mark_param.py::test_mixed[20]",
                "test_mark_param.py::test_ids[one]",
                "test_mark_param.py::test_ids[two]",
            ]
            assert_tests_found(result.output_lines, expected_patterns)
            self.assertIn("collected 6 items", result.output)

    def test_parametrize_enclosing_class_constant(self) -> None:
        """Class-level lists used as method parametrize argvalues are expanded."""
        files = {
            "test_classvar.py": textwrap.dedent("""
                import pytest

                class TestPackages:
                    packages = ["alpha", "beta"]

                    @pytest.mark.parametrize("pkg", packages)
                    def test_pkg(self, pkg):
                        assert pkg in ["alpha", "beta"]

                packages = ["global"]
                class TestRebound:
                    packages = ["alpha"]
                    @pytest.mark.parametrize("pkg", packages)
                    def test_before(self, pkg): pass
                    packages = ["beta"]
                    @pytest.mark.parametrize("pkg", packages)
                    def test_after(self, pkg): pass
                    stable = ["unchanged"]
                    @pytest.mark.parametrize("pkg", stable)
                    def test_stable(self, pkg): pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            expected_patterns = [
                "test_classvar.py::TestPackages::test_pkg[alpha]",
                "test_classvar.py::TestPackages::test_pkg[beta]",
                "test_classvar.py::TestRebound::test_before",
                "test_classvar.py::TestRebound::test_after",
                "test_classvar.py::TestRebound::test_stable[unchanged]",
            ]
            self.assertEqual(extract_test_lines(result.output_lines), expected_patterns)
            for name in ("test_before", "test_after"):
                self.assertIn(
                    f"Cannot statically expand test cases for 'test_classvar.py::TestRebound::{name}':", result.output
                )

    def test_dynamic_parametrize_still_unexpanded(self) -> None:
        """Function calls and comprehensions are not expanded."""
        files = {
            "other.py": "SHADOWED = [9]\n",
            "constants.py": textwrap.dedent("""
                from other import SHADOWED
                from enum import Enum
                class Color(Enum): RED = 1
                def get_data(): return [7]
                DATA = [1]
                DATA = get_data()
                COLORS = [Color.RED]
                COLORS = get_data()
                SHADOWED = get_data()
            """),
            "test_dynamic.py": textwrap.dedent("""
                import pytest
                from constants import DATA, COLORS, SHADOWED

                def get_data():
                    return [1, 2, 3]

                @pytest.mark.parametrize("value", get_data())
                def test_call(value):
                    pass

                @pytest.mark.parametrize("value", [x for x in range(3)])
                def test_comp(value):
                    pass

                @pytest.mark.parametrize("value", DATA)
                def test_imported(value): pass

                @pytest.mark.parametrize("value", COLORS)
                def test_imported_colors(value): pass

                @pytest.mark.parametrize("value", SHADOWED)
                def test_shadowed(value): pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")
            self.assertEqual(
                extract_test_lines(result.output_lines),
                [
                    "test_dynamic.py::test_call",
                    "test_dynamic.py::test_comp",
                    "test_dynamic.py::test_imported",
                    "test_dynamic.py::test_imported_colors",
                    "test_dynamic.py::test_shadowed",
                ],
            )
            for name in ("test_imported", "test_imported_colors", "test_shadowed"):
                self.assertIn(f"Cannot statically expand test cases for 'test_dynamic.py::{name}':", result.output)

    def test_stdlib_inheritance_skipped_gracefully(self) -> None:
        """Test that inheriting from stdlib classes doesn't crash collection (issue #131)."""
        files = {
            "test_enum_subclass.py": textwrap.dedent("""
                from enum import Enum

                class TestStatus(Enum):
                    PASSED = 1
                    FAILED = 2

                class TestReal:
                    def test_works(self):
                        pass
            """),
            "test_typed_dict.py": textwrap.dedent("""
                from typing import TypedDict

                class TestConfig(TypedDict):
                    name: str
                    value: int

                class TestActual:
                    def test_real_test(self):
                        pass
            """),
            "test_collections.py": textwrap.dedent("""
                from collections import OrderedDict

                class TestOrderedDict(OrderedDict):
                    pass

                class TestSuite:
                    def test_something(self):
                        pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # Real test methods should still be collected
            assert_tests_found(
                result.output_lines,
                [
                    "test_enum_subclass.py::TestReal::test_works",
                    "test_typed_dict.py::TestActual::test_real_test",
                    "test_collections.py::TestSuite::test_something",
                ],
            )

    def test_external_package_inheritance_skipped_gracefully(self) -> None:
        """Test that inheriting from unresolvable external packages doesn't crash collection (issue #131)."""
        files = {
            "test_external.py": textwrap.dedent("""
                from some_nonexistent_package import BaseModel

                class TestModel(BaseModel):
                    def test_method(self):
                        pass

                class TestPlain:
                    def test_plain(self):
                        pass
            """),
        }

        with create_test_project(files) as project_path:
            result = run_collection(project_path)

            self.assertEqual(result.returncode, 0, f"Collection failed: {result.output}")

            # The plain test should be collected; TestModel's own method should also be collected
            assert_tests_found(
                result.output_lines,
                [
                    "test_external.py::TestPlain::test_plain",
                    "test_external.py::TestModel::test_method",
                ],
            )


if __name__ == "__main__":
    unittest.main()
