"""Check that modules which skip themselves while they are imported do not stop a pytest run."""

from test_helpers import create_test_project

import rtest
from rtest.exit_code import ExitCodeValues
from test_utils import run_rtest


@rtest.mark.cases("workers", ["1", "2"])
def test_modules_that_skip_themselves_do_not_stop_the_run(workers: str) -> None:
    skipped = "class TestSkipped:\n    def test_one(self): assert False\n    def test_two(self): assert False\n"
    files = {
        "test_import.py": f"import pytest\nnumpy = pytest.importorskip('missing_module')\n{skipped}",
        "test_platform.py": f"import pytest\nif True:\n    pytest.skip('platform', allow_module_level=True)\n{skipped}",
        "test_unittest.py": f"import unittest\ntry:\n    import missing_module\n"
        f"except ImportError:\n    raise unittest.SkipTest('missing')\n{skipped}",
        "test_base.py": "from test_import import TestSkipped\nclass TestChild(TestSkipped): pass\n",
        "sub/pyproject.toml": "[project]\n",
        "sub/test_only.py": f"import pytest\npytest.importorskip('missing_module')\n{skipped}",
        "test_runs.py": "def test_runs(): pass\n",
    }
    with create_test_project(files) as root:
        result = run_rtest(["-n", workers], cwd=str(root))
        assert "test_import.py::TestSkipped::test_two" in result.stdout, result.output
        assert result.returncode == ExitCodeValues.OK, result.output
        assert "1 passed" in result.stdout, result.output
