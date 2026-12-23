"""Tests for the results file that native workers write."""

from test_helpers import create_test_project

from rtest.exit_code import ExitCodeValues
from test_utils import run_rtest


def test_characters_that_utf8_cannot_encode_keep_the_results() -> None:
    source = "def test_output(): print('\\udcff')\ndef test_error(): raise ValueError('\\udcff é')\n"
    with create_test_project({"test_a.py": source}) as root:
        result = run_rtest(["--runner", "native"], cwd=str(root))
        assert result.returncode == ExitCodeValues.TESTS_FAILED
        assert "1 passed, 1 error" in result.stdout, result.output
        assert "ValueError: ? é" in result.stdout, result.output
