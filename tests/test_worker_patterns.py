"""Tests for how the native worker matches python_classes and python_functions."""

from test_helpers import create_test_project

from test_utils import run_rtest


def test_patterns_without_glob_characters_are_prefixes() -> None:
    files = {
        "pyproject.toml": (
            '[tool.pytest.ini_options]\npython_classes = ["Describe"]\npython_functions = ["test_", "it_", "check_?"]\n'
        ),
        "test_prefix.py": (
            "def test_plain(): pass\n"
            "def it_works(): pass\n"
            "def check_1(): pass\n"
            "def check_10(): assert False\n"
            "def make_it_(): assert False\n"
            "class DescribeThing:\n"
            "    def it_does(self): pass\n"
            "    def helper(self): assert False\n"
            "class TestStandard:\n"
            "    def test_method(self): assert False\n"
        ),
    }
    with create_test_project(files) as project_path:
        result = run_rtest(["--runner", "native", "-n", "1"], cwd=str(project_path))

    assert result.returncode == 0, result.output
    assert "= PASSED 4 passed in " in result.stdout


def test_unittest_classes_ignore_the_patterns() -> None:
    files = {
        "pyproject.toml": '[tool.pytest.ini_options]\npython_classes = ["Describe"]\npython_functions = ["it_"]\n',
        "test_unittest.py": (
            "import unittest\n"
            "def it_works(): pass\n"
            "class TestLegacy(unittest.TestCase):\n"
            "    def testOld(self): pass\n"
            "    def it_is_not_a_test(self): self.fail()\n"
        ),
    }
    with create_test_project(files) as project_path:
        result = run_rtest(["--runner", "native", "-n", "1"], cwd=str(project_path))

    assert result.returncode == 0, result.output
    assert "= PASSED 2 passed in " in result.stdout
