import pytest

from paper_shop.__main__ import shop


@pytest.mark.parametrize(
    ("arguments", "expected"),
    [
        (
            ["browse", "writing", "blue"],
            "Writing from $1.25 to $8.50\nBlue pen (1 per pack) $1.25",
        ),
        (
            ["buy", "grid-pad=160", "--copies", "1", "2"],
            "2 x Grid pad\n6 units | goods $12.00 | postage $2.85 | total $14.85",
        ),
        (
            ["buy", "grid-pad=81", "--delivery", "pickup"],
            "2 x Grid pad\n2 units | goods $4.00 | postage $0.00 | total $4.00",
        ),
        (
            ["buy", "grid-pad=800", "blue-pen=2", "--copies", "1", "1"],
            "2 x Blue pen\n10 x Grid pad\n24 units | goods $41.00 | postage $1.90 | total $42.90",
        ),
    ],
)
def test_shop(arguments: list[str], expected: str) -> None:
    result = shop(arguments)
    if result != expected:
        pytest.fail(f"Expected {expected!r}, got {result!r}")
