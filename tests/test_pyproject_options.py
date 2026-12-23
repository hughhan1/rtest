"""Check that pytest options in pyproject.toml select the same tests as pytest."""

from pathlib import Path

from test_helpers import create_test_project

import rtest
from rtest.exit_code import ExitCodeValues
from test_utils import RtestResult, run_rtest


def run(root: Path, *args: str) -> RtestResult:
    return run_rtest(list(args), cwd=str(root))


def collected_ids(result: RtestResult) -> list[str]:
    return sorted(line.strip().replace("\\", "/") for line in result.stdout.splitlines() if line.startswith("  "))


@rtest.mark.cases("runner", ["native", "pytest"])
def test_configured_patterns_replace_the_defaults(runner: str) -> None:
    files = {
        "pyproject.toml": """
            [tool.pytest.ini_options]
            python_files = ["check_*"]
            python_classes = ["Check*"]
            python_functions = ["check_*"]
        """,
        "check_values.py": """
def check_one(): pass
def test_default_function_name(): assert False
class CheckTwo:
    def check_two(self): pass
class TestDefaultClassName:
    def check_three(self): assert False
""",
        "check_notes.txt": "not Python source\n",
        "test_default_file_name.py": "def check_four(): assert False\n",
    }
    with create_test_project(files) as root:
        listed = run(root, "--collect-only")
        assert collected_ids(listed) == ["check_values.py::CheckTwo::check_two", "check_values.py::check_one"]

        result = run(root, "--runner", runner)
        assert result.returncode == ExitCodeValues.OK, result.output
        assert "2 passed" in result.stdout, result.output


@rtest.mark.cases(
    "options",
    [
        """
            testpaths = ["tests"]
            python_classes = ["Describe"]
            python_functions = ["it_", "*_spec"]
        """,
        """
            testpaths = "tests"
            python_classes = "Describe"
            python_functions = "it_ *_spec"
        """,
    ],
    ids=["lists", "strings"],
)
def test_prefixes_and_globs_match_names(options: str) -> None:
    files = {
        "pyproject.toml": f"[tool.pytest.ini_options]\n{options}",
        "tests/test_names.py": """
def it_has_a_prefix(): pass
def matches_a_glob_spec(): pass
def orbit_(): pass
class DescribeThing:
    def it_works(self): pass
class NotDescribe:
    def it_is_ignored(self): pass
""",
        "other/test_outside.py": "def it_is_outside(): pass\n",
    }
    with create_test_project(files) as root:
        result = run(root)
        assert collected_ids(result) == [
            "tests/test_names.py::DescribeThing::it_works",
            "tests/test_names.py::it_has_a_prefix",
            "tests/test_names.py::matches_a_glob_spec",
        ]
        assert result.returncode == ExitCodeValues.OK, result.output
        assert "3 passed" in result.stdout, result.output


UNITTEST = """
import unittest
from shared import SharedCase
Alias = unittest.TestCase
if unittest:
    Unseen = unittest.TestCase
class TestShared(SharedCase):
    def testInherited(self): pass
class TestDirect(unittest.TestCase):
    def testDirect(self): pass
class TestAlias(Alias):
    def testAlias(self): pass
class TestUnseen(Unseen):
    def testUnseen(self): pass
class TestOther:
    def testOther(self): assert False
"""


@rtest.mark.cases(
    "options,files,expected",
    [
        # unittest finds its own classes and methods, whatever the patterns are.
        (
            'python_classes = "*Suite"\npython_functions = "check_*"',
            {"shared.py": "import unittest\nclass SharedCase(unittest.TestCase): pass\n", "test_a.py": UNITTEST},
            [
                "test_a.py::TestAlias::testAlias",
                "test_a.py::TestDirect::testDirect",
                "test_a.py::TestShared::testInherited",
                "test_a.py::TestUnseen::testUnseen",
            ],
        ),
        # An empty list matches nothing, which leaves unittest classes.
        (
            "python_classes = []\npython_functions = []",
            {
                "test_a.py": "import unittest\ndef test_helper(case): pass\n"
                "class TestA(unittest.TestCase):\n    def test_a(self): pass\n"
            },
            ["test_a.py::TestA::test_a"],
        ),
        # pytest ignores pyproject.toml if there is a pytest.ini.
        (
            'python_functions = "check_*"\ntestpaths = "tests"',
            {"pytest.ini": "[pytest]\n", "test_a.py": "def test_a(): pass\ndef check_a(): assert False\n"},
            ["test_a.py::test_a"],
        ),
        # A file pattern with a separator matches the end of the path.
        (
            'python_files = "unit/*.py"',
            {"tests/unit/a.py": "def test_a(): pass\n", "tests/test_b.py": "def test_b(): assert False\n"},
            ["tests/unit/a.py::test_a"],
        ),
        (
            'testpaths = "packages/*/tests"',
            {"packages/one/tests/test_a.py": "def test_a(): pass\n", "test_b.py": "def test_b(): assert False\n"},
            ["packages/one/tests/test_a.py::test_a"],
        ),
        (
            'python_files = "*.py"\nnorecursedirs = "data tests/broken"',
            {
                "build/a.py": "def test_a(): pass\n",
                "data/b.py": "not Python source\n",
                "tests/broken/c.py": "not Python source\n",
            },
            ["build/a.py::test_a"],
        ),
        # Without any existing test path, the whole project is searched.
        ('testpaths = "missing"', {"test_a.py": "def test_a(): pass\n"}, ["test_a.py::test_a"]),
        # The patterns of the root project also apply when pytest runs in a subproject.
        (
            'python_functions = "check_*"',
            {"sub/pyproject.toml": "[tool.pytest.ini_options]\n", "sub/test_a.py": "def check_a(): pass\n"},
            ["sub/test_a.py::check_a"],
        ),
    ],
    ids=[
        "unittest",
        "empty",
        "pytest-ini",
        "file-path",
        "testpaths-glob",
        "norecursedirs",
        "testpaths-missing",
        "subproject",
    ],
)
def test_options_follow_pytest_rules(options: str, files: dict[str, str], expected: list[str]) -> None:
    files = {"pyproject.toml": f"[tool.pytest.ini_options]\n{options}\n", **files}
    with create_test_project(files) as root:
        result = run(root)
        assert collected_ids(result) == expected
        assert result.returncode == ExitCodeValues.OK, result.output
        assert f"{len(expected)} passed" in result.stdout, result.output


@rtest.mark.cases(
    "args,expected",
    [
        (["packages/one"], ["packages/one/a_spec.py::test_one"]),
        (["packages/one/a_spec.py"], ["packages/one/a_spec.py::test_one"]),
        (["packages/two"], ["packages/two/check_a.py::test_two"]),
        (["packages"], ["packages/two/check_a.py::test_two"]),
    ],
    ids=["directory", "file", "without-own-options", "several-packages"],
)
def test_path_arguments_use_the_closest_configuration(args: list[str], expected: list[str]) -> None:
    files = {
        "pyproject.toml": "[tool.pytest.ini_options]\npython_files = 'check_*.py'\n",
        "packages/one/pyproject.toml": "[tool.pytest.ini_options]\npython_files = '*_spec.py'\n",
        "packages/one/a_spec.py": "def test_one(): pass\n",
        "packages/one/test_a.py": "def test_ignored(): assert False\n",
        "packages/two/pyproject.toml": "[project]\n",
        "packages/two/check_a.py": "def test_two(): pass\n",
    }
    with create_test_project(files) as root:
        result = run(root, *args)
        assert collected_ids(result) == expected
        assert result.returncode == ExitCodeValues.OK, result.output
        assert "1 passed" in result.stdout, result.output


@rtest.mark.cases("runner", ["native", "pytest"])
@rtest.mark.cases(
    "args",
    [[], ["suite"], ["suite", "suite/test_in.py"], ["suite/conftest.py", "suite/test_in.py"]],
    ids=["testpaths", "directory", "overlapping", "conftest"],
)
def test_runners_execute_only_the_collected_files(args: list[str], runner: str) -> None:
    not_collected = "def test_not_collected(): assert False\n"
    files = {
        "pyproject.toml": '[tool.pytest.ini_options]\ntestpaths = ["suite"]\n',
        "suite/conftest.py": "from .helpers import data\n",
        "suite/helpers.py": "data = 1\n",
        "suite/__init__.py": "",
        "suite/test_in.py": "def test_in(): pass\n",
        "suite/build/test_build.py": not_collected,
        "suite/venv/test_vendored.py": not_collected,
        "test_outside.py": not_collected,
    }
    with create_test_project(files) as root:
        result = run(root, "--runner", runner, *args)
        assert collected_ids(result) == ["suite/test_in.py::test_in"]
        assert result.returncode == ExitCodeValues.OK, result.output
        assert "1 passed" in result.stdout, result.output


@rtest.mark.cases("runner", ["native", "pytest"])
def test_named_paths_are_exempt_from_the_patterns(runner: str) -> None:
    passing, not_collected = "def test_one(): pass\n", "def test_one(): assert False\n"
    files = {
        "build/pyproject.toml": "",
        "build/checks.py": passing,
        "build/dist/test_dist.py": passing,
        "build/dist/venv/test_venv.py": not_collected,
        "build/dist/other.py": not_collected,
        "build/test_root.py": passing,
    }
    with create_test_project(files) as project:
        root = project / "build"
        for args, expected in [
            ([], ["test_root.py::test_one"]),
            (["checks.py"], ["checks.py::test_one"]),
            (["dist"], ["dist/test_dist.py::test_one"]),
        ]:
            result = run(root, "--runner", runner, *args)
            assert collected_ids(result) == expected
            assert result.returncode == ExitCodeValues.OK, result.output
            assert "1 passed" in result.stdout, result.output
