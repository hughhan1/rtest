"""Tests for how the native worker handles tests and modules that try to leave the interpreter."""

from test_helpers import create_test_project

from test_utils import run_rtest


def test_exit_in_a_test_or_module_keeps_other_results() -> None:
    files = {
        "test_exits.py": (
            "import sys\n"
            "def test_before(): pass\n"
            "def test_exit(): sys.exit(0)\n"
            "def test_later(): pass\n"
            "class TestSetup:\n"
            "    def setup_method(self): sys.exit(3)\n"
            "    def test_method(self): pass\n"
        ),
        "test_module_exit.py": "import sys\nsys.exit(0)\ndef test_unreached(): pass\n",
        "test_other.py": "def test_other(): pass\n",
    }
    with create_test_project(files) as project_path:
        result = run_rtest(["--runner", "native", "-n", "1"], cwd=str(project_path))

    assert result.returncode == 1, result.output
    assert "\n========== FAILED 3 passed, 3 error in " in result.stdout
    errors = result.stdout.partition("\nERRORS:\n")[2].splitlines()
    assert [line.strip() for line in errors if line.startswith(("  test_", "    SystemExit: "))] == [
        "test_module_exit.py::IMPORT_ERROR",
        "SystemExit: 0",
        "test_exits.py::TestSetup::test_method",
        "SystemExit: 3",
        "test_exits.py::test_exit",
        "SystemExit: 0",
    ]


def test_keyboard_interrupt_stops_the_worker() -> None:
    files = {
        "test_interrupt.py": (
            "from pathlib import Path\n"
            "def test_1_interrupt(): raise KeyboardInterrupt\n"
            "def test_2_later(): Path('later-ran').touch()\n"
        )
    }
    with create_test_project(files) as project_path:
        result = run_rtest(["--runner", "native", "-n", "1"], cwd=str(project_path))
        later_ran = (project_path / "later-ran").exists()

    assert result.returncode == 1, result.output
    assert "\n========== FAILED 1 worker error in " in result.stdout
    assert not later_ran
