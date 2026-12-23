"""Tests for the outcomes that the native worker reports for unusual tests."""

from test_helpers import create_test_project

from test_utils import run_rtest


def test_async_and_generator_tests_are_errors() -> None:
    files = {
        "test_unsupported.py": (
            "from concurrent.futures import Future\n"
            "from unittest import mock\n"
            "async def test_async(): assert False\n"
            "async def test_async_generator():\n"
            "    assert False\n"
            "    yield\n"
            "def test_generator():\n"
            "    assert False\n"
            "    yield\n"
            "@mock.patch('os.getcwd')\n"
            "def test_patched_generator(getcwd):\n"
            "    assert False\n"
            "    yield\n"
            "def test_sync(): pass\n"
            "def test_returned_mock(): return mock.MagicMock()\n"
            "def test_returned_awaitable():\n"
            "    class Deferred(Future):\n"
            "        __await__ = None\n"
            "    return Deferred()\n"
            "class TestMethods:\n"
            "    async def test_method(self): assert False\n"
        ),
    }
    with create_test_project(files) as project_path:
        result = run_rtest(["--runner", "native", "-n", "1"], cwd=str(project_path))

    message = "async def and generator tests are not supported by the native runner: the test returned an unconsumed"
    assert result.returncode == 1, result.output
    assert (
        "\nERRORS:\n"
        "  test_unsupported.py::TestMethods::test_method\n"
        f"    {message} coroutine\n"
        "  test_unsupported.py::test_async\n"
        f"    {message} coroutine\n"
        "  test_unsupported.py::test_async_generator\n"
        f"    {message} async_generator\n"
        "  test_unsupported.py::test_generator\n"
        f"    {message} generator\n"
        "  test_unsupported.py::test_patched_generator\n"
        f"    {message} generator\n"
        "\n"
        "========== FAILED 3 passed, 5 error in "
    ) in result.stdout
