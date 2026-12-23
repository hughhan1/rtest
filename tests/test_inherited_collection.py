"""Tests that inherited test methods are collected under every subclass, exactly as pytest does."""

import textwrap
import unittest

from test_helpers import create_test_project, extract_test_lines, run_collection

from rtest.exit_code import ExitCodeValues


class TestInheritedCollection(unittest.TestCase):
    """Compare complete node ID lists, so that a missing and a repeated test both fail."""

    def assert_collected(self, files: dict[str, str], expected: list[str]) -> None:
        with create_test_project({path: textwrap.dedent(source) for path, source in files.items()}) as project_path:
            result = run_collection(project_path)
        node_ids = sorted(line.replace("\\", "/") for line in extract_test_lines(result.output_lines))
        self.assertEqual(node_ids, expected, result.output)

    def test_base_class_accessed_through_imported_module(self) -> None:
        """A base class written as `module.Base` is found for every way of importing the module."""
        files = {
            "pkg/__init__.py": "",
            "pkg/shared.py": """
                class SharedTests:
                    def test_shared(self):
                        pass
            """,
            "pkg/test_relative.py": """
                from . import shared

                class TestRelative(shared.SharedTests):
                    pass
            """,
            "test_dotted.py": """
                import pkg.shared

                class TestDotted(pkg.shared.SharedTests):
                    pass
            """,
            "test_from_package.py": """
                from pkg import shared

                class TestFromPackage(shared.SharedTests):
                    pass
            """,
        }

        self.assert_collected(
            files,
            [
                "pkg/test_relative.py::TestRelative::test_shared",
                "test_dotted.py::TestDotted::test_shared",
                "test_from_package.py::TestFromPackage::test_shared",
            ],
        )

    def test_base_class_defined_in_package_init(self) -> None:
        """Relative imports in a package's __init__.py start from that package."""
        files = {
            "pkg/__init__.py": """
                from .shared import SharedTests

                class PackageTests(SharedTests):
                    def test_package(self):
                        pass
            """,
            "pkg/shared.py": """
                class SharedTests:
                    def test_shared(self):
                        pass
            """,
            "test_child.py": """
                from pkg import PackageTests

                class TestChild(PackageTests):
                    pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_child.py::TestChild::test_package",
                "test_child.py::TestChild::test_shared",
            ],
        )

    def test_base_class_imported_from_another_module(self) -> None:
        """A name that a module only imports stands for the class it refers to."""
        files = {
            "pkg/__init__.py": "from .impl import SharedTests as Shared",
            "pkg/impl.py": """
                from ....outside import Unrelated

                class Other(Unrelated):
                    pass

                class SharedTests:
                    def test_shared(self):
                        pass
            """,
            "test_child.py": """
                from pkg import Shared

                class TestChild(Shared):
                    pass
            """,
        }

        self.assert_collected(files, ["test_child.py::TestChild::test_shared"])

    def test_unreadable_base_module_keeps_the_tests_of_its_subclasses(self) -> None:
        files = {
            "test_child.py": """
                from legacy import Base

                class TestChild(Base):
                    def test_own(self):
                        pass
            """,
        }
        with create_test_project({path: textwrap.dedent(source) for path, source in files.items()}) as project_path:
            (project_path / "legacy.py").write_bytes(b"# coding: latin-1\nNAME = '\xe9'\nclass Base: pass\n")
            result = run_collection(project_path)

        self.assertEqual(result.returncode, ExitCodeValues.OK, result.output)
        self.assertEqual(extract_test_lines(result.output_lines), ["test_child.py::TestChild::test_own"])
        self.assertIn("cannot collect tests inherited from module 'legacy'", result.output)
