import numpy as np

from paper_shop.catalog import BULK_MINIMUM, BY_CODE, DISCOUNT_PERCENT, money
from paper_shop.postage import PACKING_FEE


def line_amount(code: str, quantity: int) -> int:
    product = BY_CODE[code]
    if quantity <= 0:
        message = f"Quantity for {code} must be positive, got {quantity}"
        raise ValueError(message)
    gross = product.cents * quantity
    if quantity >= BULK_MINIMUM:
        discount = gross * DISCOUNT_PERCENT // 100
        return gross - discount
    return gross


def receipt_total(quantities: dict[str, int], delivery: str) -> int:
    goods = sum(line_amount(code, count) for code, count in quantities.items())
    postage = PACKING_FEE
    if delivery == "pickup":
        postage = 0
    return postage + goods


def shipment_units(quantities: dict[str, int], copies: tuple[int, ...]) -> int:
    units = np.array(list(quantities.values()), dtype=object)
    shipments = np.array(copies, dtype=object)
    packing_grid = units[:, None] * shipments
    return int(packing_grid.sum())


def issue_receipt(
    quantities: dict[str, int], delivery: str, copies: tuple[int, ...], quote: int
) -> str:
    total = receipt_total(quantities, delivery)
    if total != quote:
        message = f"Quoted {quote} cents but receipt totals {total} cents"
        raise ValueError(message)
    goods = sum(line_amount(code, count) for code, count in quantities.items())
    count = shipment_units(quantities, copies)
    orders = sum(copies)
    postage = (total - goods) * orders
    return (
        f"{count} units | goods {money(goods * orders)} | "
        f"postage {money(postage)} | total {money(total * orders)}"
    )
