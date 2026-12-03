"""Shop inventory, purchasing calculations, and shelf signage."""

from dataclasses import dataclass

from paper_shop.postage import PACKING_FEE


@dataclass(frozen=True)
class Product:
    code: str
    title: str
    department: str
    cents: int
    pack_size: int


PRODUCTS = (
    Product(
        code="grid-pad",
        title="Grid pad",
        department="paper",
        cents=200,
        pack_size=80,
    ),
    Product(
        code="lined-pad",
        title="Lined pad",
        department="paper",
        cents=200,
        pack_size=80,
    ),
    Product(
        code="dot-notebook",
        title="Dotted notebook",
        department="paper",
        cents=550,
        pack_size=96,
    ),
    Product(
        code="plain-notebook",
        title="Plain notebook",
        department="paper",
        cents=450,
        pack_size=96,
    ),
    Product(
        code="index-cards",
        title="Index cards",
        department="paper",
        cents=225,
        pack_size=50,
    ),
    Product(
        code="sticky-notes",
        title="Sticky notes",
        department="paper",
        cents=175,
        pack_size=100,
    ),
    Product(
        code="tracing-sheets",
        title="Tracing sheets",
        department="paper",
        cents=325,
        pack_size=25,
    ),
    Product(
        code="drawing-pad",
        title="Drawing pad",
        department="paper",
        cents=475,
        pack_size=30,
    ),
    Product(
        code="graph-sheets",
        title="Graph sheets",
        department="paper",
        cents=350,
        pack_size=50,
    ),
    Product(
        code="blue-pen",
        title="Blue pen",
        department="writing",
        cents=125,
        pack_size=1,
    ),
    Product(
        code="black-pen",
        title="Black pen",
        department="writing",
        cents=125,
        pack_size=1,
    ),
    Product(
        code="red-pen",
        title="Red pen",
        department="writing",
        cents=150,
        pack_size=1,
    ),
    Product(
        code="brush-pen",
        title="Brush pen",
        department="writing",
        cents=295,
        pack_size=1,
    ),
    Product(
        code="pencil-set",
        title="Drawing pencils",
        department="writing",
        cents=425,
        pack_size=6,
    ),
    Product(
        code="chalk-pack",
        title="Chalk sticks",
        department="writing",
        cents=250,
        pack_size=12,
    ),
    Product(
        code="highlighters",
        title="Highlighters",
        department="writing",
        cents=375,
        pack_size=4,
    ),
    Product(
        code="binder-clips",
        title="Binder clips",
        department="filing",
        cents=225,
        pack_size=12,
    ),
    Product(
        code="paper-clips",
        title="Paper clips",
        department="filing",
        cents=175,
        pack_size=100,
    ),
    Product(
        code="file-folders",
        title="File folders",
        department="filing",
        cents=350,
        pack_size=10,
    ),
    Product(
        code="tab-dividers",
        title="Tab dividers",
        department="filing",
        cents=275,
        pack_size=8,
    ),
    Product(
        code="label-sheets",
        title="Label sheets",
        department="filing",
        cents=450,
        pack_size=20,
    ),
    Product(
        code="small-envelopes",
        title="Small envelopes",
        department="mailing",
        cents=300,
        pack_size=25,
    ),
    Product(
        code="large-envelopes",
        title="Large envelopes",
        department="mailing",
        cents=400,
        pack_size=20,
    ),
    Product(
        code="parcel-tags",
        title="Parcel tags",
        department="mailing",
        cents=325,
        pack_size=30,
    ),
    Product(
        code="address-labels",
        title="Address labels",
        department="mailing",
        cents=200,
        pack_size=60,
    ),
    Product(
        code="packing-tape",
        title="Packing tape",
        department="mailing",
        cents=375,
        pack_size=1,
    ),
    Product(
        code="stamp-pad",
        title="Stamp pad",
        department="mailing",
        cents=575,
        pack_size=1,
    ),
    Product(
        code="padded-mailers",
        title="Padded mailers",
        department="mailing",
        cents=650,
        pack_size=10,
    ),
    Product(
        code="document-wallet",
        title="Document wallet",
        department="filing",
        cents=225,
        pack_size=1,
    ),
    Product(
        code="paint-markers",
        title="Paint markers",
        department="writing",
        cents=850,
        pack_size=4,
    ),
)
BY_CODE = {product.code: product for product in PRODUCTS}
BULK_MINIMUM = 10
DISCOUNT_PERCENT = 10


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


def current_quote(quantities: dict[str, int], delivery: str) -> int:
    goods = sum(line_amount(code, count) for code, count in quantities.items())
    postage = PACKING_FEE
    if delivery == "pickup":
        postage = 0
    return goods + postage


def department_stock(department: str) -> tuple[Product, ...]:
    return tuple(product for product in PRODUCTS if product.department == department)


def search_titles(words: str) -> tuple[Product, ...]:
    """Match all words in any order, ignoring case."""
    terms = words.casefold().split()
    return tuple(
        product for product in PRODUCTS if all(term in product.title.casefold() for term in terms)
    )


def money(cents: int) -> str:
    dollars, change = divmod(abs(cents), 100)
    sign = "-" if cents < 0 else ""
    return f"{sign}${dollars}.{change:02d}"


def price_range(department: str) -> tuple[int, int]:
    """Return the two shelf prices shown on the department sign."""
    cheapest = min(product.cents for product in department_stock(department))
    dearest = max(product.cents for product in department_stock(department))
    return cheapest, dearest


def shelf_card(code: str) -> str:
    product = BY_CODE[code]
    return f"{product.title} ({product.pack_size} per pack) {money(product.cents)}"


def department_sign(department: str) -> str:
    low, high = price_range(department)
    return f"{department.title()} from {money(low)} to {money(high)}"


def packs_needed(code: str, pieces: int) -> int:
    """Round a request for loose pieces up to whole packs."""
    if pieces < 0:
        message = f"Piece count must be nonnegative, got {pieces}"
        raise ValueError(message)
    size = BY_CODE[code].pack_size
    return (pieces + size - 1) // size


def packing_list(quantities: dict[str, int]) -> tuple[str, ...]:
    return tuple(
        f"{quantity} x {BY_CODE[code].title}" for code, quantity in sorted(quantities.items())
    )
