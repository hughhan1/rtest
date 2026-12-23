"""Integration tests for the native rtest runner."""

import json
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import TypedDict

from test_helpers import run_project

import rtest
from rtest.exit_code import ExitCodeValues
from rtest.mark import PARAMETRIZE_DEPRECATION_MSG, SKIP_DEPRECATION_MSG

FIXTURES_DIR = Path(__file__).parent.parent / "test_utils" / "fixtures"


class WorkerResultDict(TypedDict, total=False):
    """Type for test result JSON objects from the worker."""

    nodeid: str
    outcome: str
    duration_ms: float
    stdout: str
    stderr: str
    error: dict[str, str] | None
    error_type: str | None


def read_results(output_file: Path) -> list[WorkerResultDict]:
    """Parse the JSON Lines results written by the worker."""
    with output_file.open() as f:
        return [json.loads(line) for line in f if line.strip()]


def run_worker(test_file: Path, root: Path, output_file: Path, expected_exit: int = 0) -> list[WorkerResultDict]:
    """Run the worker on a test file and return results."""
    result = subprocess.run(
        [
            sys.executable,
            "-m",
            "rtest.worker",
            "--root",
            str(root),
            "--out",
            str(output_file),
            str(test_file),
        ],
        capture_output=True,
        text=True,
        cwd=str(root),
    )

    assert result.returncode == expected_exit, result.stderr

    if not output_file.exists():
        raise AssertionError(f"Output file not created. stderr: {result.stderr}")

    return read_results(output_file)


class TestParametrizeIntegration:
    """Integration tests for parametrize functionality."""

    def test_empty_and_hyphenated_ids_remain_real_id_components(self) -> None:
        from test_helpers import extract_test_lines, run_collection

        with tempfile.TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            test_file = root / "test_ids.py"
            test_file.write_text(
                "import rtest\n"
                "@rtest.mark.cases('x', [''])\n"
                "def test_empty(x): assert x == ''\n"
                "@rtest.mark.cases('x', [1], ids=[''])\n"
                "def test_explicit(x): assert x == 1\n"
                "@rtest.mark.cases('text,number', [('', -2), ('a-b', -3)])\n"
                "def test_row(text, number): assert number < 0\n"
                "def test_plain(): pass\n"
            )
            expected = [
                "test_ids.py::test_empty[]",
                "test_ids.py::test_explicit[]",
                "test_ids.py::test_plain",
                "test_ids.py::test_row[--2]",
                "test_ids.py::test_row[a-b--3]",
            ]
            collected = run_collection(root)
            assert collected.returncode == 0, collected.output
            assert sorted(extract_test_lines(collected.output_lines)) == expected
            results = run_worker(test_file, root, root / "results.jsonl")
            assert [result["nodeid"] for result in results] == expected
            assert all(result["outcome"] == "passed" for result in results)

    def test_partial_and_extra_ids(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            test_file = root / "test_ids.py"
            test_file.write_text(
                "import rtest\n"
                "@rtest.mark.cases('x', [1, 1, 2], ids=['1'])\n"
                "def test_partial(x): assert x > 0\n"
                "@rtest.mark.cases('x', [1], ids=['used', 'unused'])\n"
                "def test_extra(x): assert x == 1\n"
                "@rtest.mark.cases('x', [3], ids=[])\n"
                "def test_empty_ids(x): assert x == 3\n"
                "@rtest.mark.cases('x', [], ids=['unused'])\n"
                "def test_no_values(x): assert False\n"
            )
            results = run_worker(test_file, root, root / "results.jsonl")
            assert [result["nodeid"] for result in results] == [
                "test_ids.py::test_empty_ids[3]",
                "test_ids.py::test_extra[used]",
                "test_ids.py::test_partial[1]",
                "test_ids.py::test_partial[1_1]",
                "test_ids.py::test_partial[2]",
            ]
            assert all(result["outcome"] == "passed" for result in results)

    def test_parameterized_fixture_ids_and_execution(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            results = run_worker(
                FIXTURES_DIR / "test_parametrize.py", FIXTURES_DIR.parent.parent, Path(tmp_dir) / "results.jsonl"
            )

        by_test: dict[str, list[str]] = {}
        for result in results:
            name = result["nodeid"].split("::", 1)[1]
            by_test.setdefault(name.partition("[")[0], []).append(name)
        assert {name: len(ids) for name, ids in by_test.items()} == {
            "test_single_param": 3,
            "test_multi_param": 3,
            "test_stacked_params": 4,
            "test_with_ids": 2,
            "test_no_params": 1,
            "test_function_call_params": 3,
            "test_object_params": 2,
            "test_stdlib_object_params": 2,
        }
        for name, suffixes in {
            "test_single_param": ["1", "2", "3"],
            "test_multi_param": ["1-2", "3-4", "5-6"],
            "test_stacked_params": ["1-10", "1-20", "2-10", "2-20"],
            "test_with_ids": ["one", "two"],
            "test_function_call_params": ["4", "6", "8"],
        }.items():
            assert by_test[name] == [f"{name}[{suffix}]" for suffix in suffixes]
        assert by_test["test_no_params"] == ["test_no_params"]
        assert all(result["outcome"] == "passed" for result in results)


class TestSkipIntegration:
    """Integration tests for skip functionality."""

    def test_function_and_class_skips_preserve_reasons(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            results = run_worker(
                FIXTURES_DIR / "test_skip.py", FIXTURES_DIR.parent.parent, Path(tmp_dir) / "results.jsonl"
            )
        assert len(results) == 5
        assert {
            result["nodeid"].split("::", 1)[1]: (result["outcome"], (result.get("error") or {}).get("reason"))
            for result in results
        } == {
            "TestSkippedClass::test_method1": ("skipped", "entire class skipped"),
            "TestSkippedClass::test_method2": ("skipped", "entire class skipped"),
            "test_skipped_with_reason": ("skipped", "not implemented"),
            "test_skipped_without_reason": ("skipped", ""),
            "test_not_skipped": ("passed", None),
        }


class TestClassDiscovery:
    """Integration tests for test class discovery."""

    def test_class_methods_parameters_skips_and_setup(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_dir:
            results = run_worker(
                FIXTURES_DIR / "test_class.py", FIXTURES_DIR.parent.parent, Path(tmp_dir) / "results.jsonl"
            )
        assert len(results) == 11
        assert {result["nodeid"].split("::", 1)[1]: result["outcome"] for result in results} == {
            "TestBasicClass::test_method1": "passed",
            "TestBasicClass::test_method2": "passed",
            "TestParametrizedClass::test_param_method[1]": "passed",
            "TestParametrizedClass::test_param_method[2]": "passed",
            "TestParametrizedClass::test_normal_method": "passed",
            "TestMixedClass::test_normal": "passed",
            "TestMixedClass::test_skipped": "skipped",
            "TestWithSetup::test_uses_setup": "passed",
            "TestBase::test_inherited": "passed",
            "TestChild::test_inherited": "passed",
            "TestChild::test_own_method": "passed",
        }


class TestOutcomes:
    """Integration tests for different test outcomes."""

    def test_all_outcomes(self) -> None:
        """Validate all test outcome types in single run."""
        with tempfile.TemporaryDirectory() as tmp_dir:
            tmp_path = Path(tmp_dir)
            output_file = tmp_path / "results.jsonl"
            results = run_worker(
                FIXTURES_DIR / "test_outcomes.py",
                FIXTURES_DIR.parent.parent,
                output_file,
                expected_exit=1,
            )

            assert len(results) == 4
            by_name = {result["nodeid"].split("::", 1)[1]: result for result in results}
            assert {name: result["outcome"] for name, result in by_name.items()} == {
                "test_pass": "passed",
                "test_fail": "failed",
                "test_error": "error",
                "test_pass_with_output": "passed",
            }
            assert by_name["test_fail"]["error_type"] == AssertionError.__name__
            assert by_name["test_error"]["error_type"] == RuntimeError.__name__
            assert by_name["test_pass_with_output"]["stdout"].strip() == "stdout message"
            assert by_name["test_pass_with_output"]["stderr"].strip() == "stderr message"


class TestWorkerExitCode:
    """Tests for worker exit code behavior."""

    def test_exit_code_zero_on_skip_only(self) -> None:
        """Worker exits with 0 when tests are only skipped (no failures)."""
        with tempfile.TemporaryDirectory() as tmp_dir:
            tmp_path = Path(tmp_dir)
            skip_only = tmp_path / "test_skip_only.py"
            skip_only.write_text(
                'import rtest\n\n@rtest.mark.skip(reason="skip")\ndef test_skipped():\n    assert False\n'
            )
            output_file = tmp_path / "results.jsonl"
            results = run_worker(skip_only, tmp_path, output_file)
            assert len(results) == 1
            assert results[0]["outcome"] == "skipped"


class TestNativeRunnerCLI:
    """Integration tests for the native runner via CLI."""

    def test_native_runner_collect_only(self) -> None:
        """--runner native --collect-only lists tests without running them."""
        result = run_project(
            {"test_example.py": "def test_one(): assert False\ndef test_two(): assert False\n"},
            "--runner",
            "native",
            "--collect-only",
        )
        assert result.returncode == ExitCodeValues.OK
        assert "test_example.py::test_one" in result.stdout
        assert "test_example.py::test_two" in result.stdout

    def test_native_runner_summarizes_all_workers(self) -> None:
        """The summary adds up plain, parametrized and skipped tests from every worker."""
        files = {f"test_file{i}.py": f"def test_{i}(): assert True\n" for i in range(4)}
        files["test_param.py"] = 'import rtest\n\n@rtest.mark.cases("x", [1, 2, 3])\ndef test_param(x): assert x > 0\n'
        files["test_skip.py"] = (
            'import rtest\n\n@rtest.mark.skip(reason="test skip")\ndef test_skipped(): assert False\n'
            "\ndef test_pass(): assert True\n"
        )
        result = run_project(files, "--runner", "native", "-n", "2")
        assert result.returncode == ExitCodeValues.OK
        assert "Running 6 test file(s) with 2 worker(s)" in result.stdout
        assert "PASSED 8 passed, 1 skipped in" in result.stdout


class TestPytestMarkerCompatibility:
    """Tests for pytest marker compatibility with deprecation warnings."""

    def test_pytest_markers_work_with_deprecation(self) -> None:
        """@pytest.mark.parametrize and @pytest.mark.skip work but emit deprecation warnings."""
        with tempfile.TemporaryDirectory() as tmp_dir:
            output_file = Path(tmp_dir) / "results.jsonl"
            result = subprocess.run(
                [
                    sys.executable,
                    "-W",
                    "always",
                    "-m",
                    "rtest.worker",
                    "--root",
                    str(FIXTURES_DIR.parent.parent),
                    "--out",
                    str(output_file),
                    str(FIXTURES_DIR / "test_pytest_compat.py"),
                ],
                capture_output=True,
                text=True,
                cwd=str(FIXTURES_DIR.parent.parent),
            )
            assert result.returncode == 0, result.stderr
            results = read_results(output_file)

        assert len(results) == 5
        assert {result["nodeid"].split("::", 1)[1]: result["outcome"] for result in results} == {
            "test_pytest_parametrize[1]": "passed",
            "test_pytest_parametrize[2]": "passed",
            "test_pytest_parametrize[3]": "passed",
            "test_pytest_skip": "skipped",
            "test_normal": "passed",
        }
        assert PARAMETRIZE_DEPRECATION_MSG.format(func_name="test_pytest_parametrize") in result.stderr
        assert SKIP_DEPRECATION_MSG.format(func_name="test_pytest_skip") in result.stderr


class TestDiscoveryPatterns:
    """Tests for the python_files, python_classes and python_functions options."""

    @rtest.mark.cases(
        "files,passed",
        [
            (
                {
                    "test_example.py": (
                        "def test_default(): assert True\n"
                        "def check_invalid(): assert False\n"
                        "class TestValid:\n"
                        "    def test_one(self): assert True\n"
                        "class CheckInvalid:\n"
                        "    def test_two(self): assert False\n"
                    ),
                    "example_test.py": "def test_suffix(): assert True\n",
                    "check_other.py": "def test_nonstandard(): assert False\n",
                },
                3,
            ),
            (
                {
                    "pyproject.toml": '[tool.pytest.ini_options]\npython_files = ["check_*.py", "*_spec.py"]\n',
                    "check_validation.py": "def test_one(): assert True\n",
                    "user_spec.py": "def test_two(): assert True\n",
                    "test_standard.py": "def test_three(): assert False\n",
                },
                2,
            ),
            (
                {
                    "pyproject.toml": '[tool.pytest.ini_options]\npython_classes = ["Check*", "*Suite", "*Spec*"]\n',
                    "test_classes.py": (
                        "class CheckValidation:\n"
                        "    def test_one(self): assert True\n"
                        "class UserSuite:\n"
                        "    def test_two(self): assert True\n"
                        "class UserSpecCase:\n"
                        "    def test_three(self): assert True\n"
                        "class TestStandard:\n"
                        "    def test_four(self): assert False\n"
                    ),
                },
                3,
            ),
            (
                {
                    "pyproject.toml": '[tool.pytest.ini_options]\npython_functions = ["check_*", "*_test"]\n',
                    "test_functions.py": (
                        "def check_validation(): assert True\n"
                        "def user_test(): assert True\n"
                        "def test_standard(): assert False\n"
                        "class TestValidation:\n"
                        "    def check_one(self): assert True\n"
                        "    def method_test(self): assert True\n"
                        "    def test_three(self): assert False\n"
                    ),
                },
                4,
            ),
        ],
        ids=["defaults", "python_files", "python_classes", "python_functions"],
    )
    def test_native_runner_selects_matching_definitions(self, files: dict[str, str], passed: int) -> None:
        """Definitions the patterns must exclude fail when run, so the summary pins the selection."""
        result = run_project(files, "--runner", "native", "-n", "1")
        assert result.returncode == ExitCodeValues.OK
        assert f"PASSED {passed} passed in" in result.stdout


class TestSysPathBehavior:
    """Tests for sys.path setup during test execution."""

    def test_sibling_module_imports(self) -> None:
        """Test files can import from sibling modules in the same directory."""
        result = run_project(
            {
                "helper_module.py": "def helper_func(): return 42\n",
                "test_uses_helper.py": (
                    "from helper_module import helper_func\n\n"
                    "def test_import_works():\n    assert helper_func() == 42\n"
                ),
            },
            "--runner",
            "native",
            "-n",
            "1",
        )
        assert result.returncode == ExitCodeValues.OK
        assert "1 passed" in result.stdout
