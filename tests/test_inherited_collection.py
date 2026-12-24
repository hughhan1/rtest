"""Tests that inherited test methods are collected under every subclass, exactly as pytest does."""

import textwrap
import unittest

from test_helpers import create_test_project, extract_test_lines, run_collection

from rtest.exit_code import ExitCodeValues
from test_utils import RtestResult


class TestInheritedCollection(unittest.TestCase):
    """Compare complete node ID lists, so that a missing and a repeated test both fail."""

    def assert_collected(self, files: dict[str, str], expected: list[str], cwd: str = ".") -> RtestResult:
        with create_test_project({path: textwrap.dedent(source) for path, source in files.items()}) as project_path:
            result = run_collection(project_path / cwd)
        node_ids = [line.replace("\\", "/") for line in extract_test_lines(result.output_lines)]
        self.assertEqual(node_ids, expected, result.output)
        return result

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
                "test_child.py::TestChild::test_shared",
                "test_child.py::TestChild::test_package",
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

                class Local:
                    def test_local(self):
                        pass

                class TestChild(Local, Shared):
                    pass
            """,
        }

        self.assert_collected(files, ["test_child.py::TestChild::test_shared", "test_child.py::TestChild::test_local"])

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

    def test_inherited_cases_follow_method_resolution_order(self) -> None:
        """A test that several bases define is collected once, with the cases of the definition Python picks."""
        files = {
            "test_resolution.py": """
                import pytest

                class Shared:
                    @pytest.mark.parametrize("value", [1, 2])
                    def test_same(self, value):
                        pass

                class Inherits(Shared):
                    pass

                class Overrides(Shared):
                    def test_same(self):
                        pass

                class Unrelated:
                    @pytest.mark.parametrize("value", [3])
                    def test_same(self, value):
                        pass

                class TestFirstBaseWins(Unrelated, Overrides):
                    pass

                class TestOverrideBeatsSharedAncestor(Inherits, Overrides):
                    pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_resolution.py::TestFirstBaseWins::test_same[3]",
                "test_resolution.py::TestOverrideBeatsSharedAncestor::test_same",
            ],
        )

    def test_local_helper_classes_pass_on_their_tests(self) -> None:
        """Classes outside python_classes contribute tests to test classes, but are not collected themselves."""
        files = {
            "test_chain.py": """
                class Base:
                    def test_base(self):
                        pass

                class Mixin(Base):
                    def test_mixin(self):
                        pass

                class TestInheritsEverything(Mixin):
                    pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_chain.py::TestInheritsEverything::test_base",
                "test_chain.py::TestInheritsEverything::test_mixin",
            ],
        )

    def test_name_bound_to_something_else_hides_inherited_test(self) -> None:
        """A class can disable an inherited test, and a fixture or property is not a test under any name."""
        files = {
            "test_hidden.py": """
                import pytest

                class Base:
                    def test_none(self):
                        pass

                    def test_annotated(self):
                        pass

                    def test_chained(self):
                        pass

                    def test_list(self):
                        pass

                    def test_kept(self):
                        pass

                    @pytest.mark.property
                    def test_marked(self):
                        pass

                    @pytest.fixture
                    def test_fixture(self):
                        return 1

                    @property
                    def test_property(self):
                        return 1

                class TestChild(Base):
                    test_none = test_chained = None
                    test_annotated: object = None
                    test_list = []
                    test_kept = Base.test_kept
                    test_marked: object

                    def test_own(self, test_fixture):
                        pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_hidden.py::TestChild::test_kept",
                "test_hidden.py::TestChild::test_marked",
                "test_hidden.py::TestChild::test_own",
            ],
        )

    def test_marks_add_up_along_the_inheritance_chain(self) -> None:
        files = {
            "test_marks.py": """
                import pytest

                @pytest.mark.parametrize("outer", ["a", "b"])
                class Base:
                    @pytest.mark.parametrize("inner", [1])
                    def test_base(self, outer, inner):
                        pass

                @pytest.mark.parametrize("own", ["x"])
                class TestReal(Base):
                    def test_base(self, outer, own):
                        pass

                class TestInherited(TestReal):
                    pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_marks.py::TestReal::test_base[a-x]",
                "test_marks.py::TestReal::test_base[b-x]",
                "test_marks.py::TestInherited::test_base[a-x]",
                "test_marks.py::TestInherited::test_base[b-x]",
            ],
        )

    def test_base_class_means_closest_definition_above(self) -> None:
        """A helper class can extend an earlier class of the same name, or one that a star import provides."""
        files = {
            "shared.py": """
                class Shared:
                    pass
            """,
            "test_redefined.py": """
                from shared import *

                class Shared(Shared):
                    def test_shared(self):
                        pass

                class TestShared(Shared):
                    pass

                class TestStar(TestStar):
                    def test_star(self):
                        pass

                class Base:
                    def test_first(self):
                        pass

                class TestFirst(Base):
                    pass

                class Base(Base):
                    def test_second(self):
                        pass

                class TestSecond(Base):
                    pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_redefined.py::TestShared::test_shared",
                "test_redefined.py::TestStar::test_star",
                "test_redefined.py::TestFirst::test_first",
                "test_redefined.py::TestSecond::test_first",
                "test_redefined.py::TestSecond::test_second",
            ],
        )

    def test_abstract_classes_are_left_out(self) -> None:
        """A class with open abstract methods is not collected, unless an unknown base may implement them."""
        files = {
            "test_abstract.py": """
                import abc

                class Contract(abc.ABC):
                    @property
                    @abc.abstractmethod
                    def subject(self): ...

                    def test_contract(self):
                        assert self.subject

                class TestAbstract(Contract): pass

                class TestAbstractMeta(metaclass=abc.ABCMeta):
                    @abc.abstractmethod
                    def subject(self): ...

                    def test_open(self): pass

                class TestConcrete(Contract):
                    subject = 1

                def make_base():
                    return type("Base", (), {"subject": 1})

                class TestUnknownBase(make_base(), Contract): pass

                class TestWithoutMetaclass:
                    @abc.abstractmethod
                    def subject(self): ...

                    def test_runs(self): pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_abstract.py::TestConcrete::test_contract",
                "test_abstract.py::TestUnknownBase::test_contract",
                "test_abstract.py::TestWithoutMetaclass::test_runs",
            ],
        )

    def test_constructor_next_to_an_unknown_base_keeps_the_tests(self) -> None:
        """The unknown base may be a unittest class, for which a constructor is allowed."""
        files = {
            "test_client.py": """
                from not_installed import WebTest

                class ClientMixin:
                    def __init__(self, *args): super().__init__(*args)

                class TestPages(ClientMixin, WebTest):
                    def test_home(self): pass
            """,
        }

        self.assert_collected(files, ["test_client.py::TestPages::test_home"])

    def test_unittest_rules_apply_to_every_test_case_class(self) -> None:
        """unittest sorts tests by name and calls the constructor itself, also for classes built on TestCase."""
        files = {
            "shared.py": """
                import unittest

                class SharedCase(unittest.TestCase):
                    def __init__(self, *args):
                        super().__init__(*args)
            """,
            "test_unittest.py": """
                import unittest

                import shared
                from django.test import SimpleTestCase

                Case = unittest.TestCase

                class TestImported(shared.SharedCase):
                    def test_imported(self):
                        pass

                class TestDirect(SimpleTestCase):
                    def __init__(self, *args):
                        super().__init__(*args)

                    def test_direct(self):
                        pass

                class TestAlias(Case):
                    def __init__(self, *args):
                        super().__init__(*args)

                    def test_second(self):
                        pass

                    def test_first(self):
                        pass
            """,
        }

        self.assert_collected(
            files,
            [
                "test_unittest.py::TestImported::test_imported",
                "test_unittest.py::TestDirect::test_direct",
                "test_unittest.py::TestAlias::test_first",
                "test_unittest.py::TestAlias::test_second",
            ],
        )

    def test_local_helper_constructor_excludes_subclass(self) -> None:
        """A constructor on a local helper class makes its test subclasses uncollectable."""
        files = {
            "test_constructor.py": """
                class Helper:
                    def __init__(self):
                        pass

                class TestExcluded(Helper):
                    def test_excluded(self):
                        pass

                class TestCollected:
                    def test_collected(self):
                        pass
            """,
        }

        result = self.assert_collected(files, ["test_constructor.py::TestCollected::test_collected"])
        self.assertIn(
            "cannot collect test class 'TestExcluded' because it has a __init__ constructor",
            result.output,
        )

    def test_local_helper_with_import_above_working_directory(self) -> None:
        """A helper whose own base lies outside the working directory does not fail the module."""
        files = {
            "pkg/__init__.py": "",
            "pkg/settings.py": """
                class Settings:
                    debug = True
            """,
            "pkg/tests/__init__.py": "",
            "pkg/tests/test_settings.py": """
                from ..settings import Settings

                class Helper(Settings):
                    pass

                class TestSettings(Helper):
                    def test_debug(self):
                        assert self.debug
            """,
        }

        self.assert_collected(files, ["test_settings.py::TestSettings::test_debug"], cwd="pkg/tests")

    def test_directory_named_like_stdlib_module(self) -> None:
        """Inheritance within a file does not depend on the name of the file's directory."""
        files = {
            "platform/test_local.py": """
                class TestBase:
                    def test_base(self):
                        pass

                class TestChild(TestBase):
                    def test_child(self):
                        pass
            """,
        }

        self.assert_collected(
            files,
            [
                "platform/test_local.py::TestBase::test_base",
                "platform/test_local.py::TestChild::test_base",
                "platform/test_local.py::TestChild::test_child",
            ],
        )
