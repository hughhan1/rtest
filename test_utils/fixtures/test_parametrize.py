"""Fixture tests for parametrize functionality."""

import rtest


class Point:
    """Helper class for testing object params."""

    def __init__(self, x: int, y: int) -> None:
        self.x = x
        self.y = y


@rtest.mark.cases("x", [1, 2, 3])
def test_single_param(x: int) -> None:
    """Test with single parameter."""
    assert x > 0


@rtest.mark.cases("b", [10, 20])
@rtest.mark.cases("a", [1, 2])
def test_stacked_params(a: int, b: int) -> None:
    """Test with stacked parametrize (cartesian product)."""
    assert a < b


@rtest.mark.cases("x", [1, 2], ids=["one", "two"])
def test_with_ids(x: int) -> None:
    """Test with explicit IDs."""
    assert x > 0


@rtest.mark.cases("pt", [Point(1, 2), Point(3, 4)])
def test_object_params(pt: Point) -> None:
    """Test with custom object instances as parameters."""
    assert pt.x < pt.y
