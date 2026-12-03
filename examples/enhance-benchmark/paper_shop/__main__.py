import argparse
import sys

from paper_shop.catalog import (
    current_quote,
    department_sign,
    packing_list,
    packs_needed,
    search_titles,
    shelf_card,
)
from paper_shop.receipts import issue_receipt


def shop(argv: list[str]) -> str:
    parser = argparse.ArgumentParser(prog="paper_shop")
    commands = parser.add_subparsers(dest="command", required=True)
    browse = commands.add_parser("browse")
    browse.add_argument("department")
    browse.add_argument("keywords")
    buy = commands.add_parser("buy")
    buy.add_argument("items", metavar="CODE=PIECES", nargs="+")
    buy.add_argument("--delivery", choices=("pickup", "mail"), default="mail")
    buy.add_argument("--copies", type=int, nargs="+", default=[1])
    args = parser.parse_args(argv)
    if args.command == "browse":
        cards = [
            shelf_card(item.code)
            for item in search_titles(args.keywords)
            if item.department == args.department
        ]
        return "\n".join([department_sign(args.department), *cards])
    pieces: dict[str, int] = {}
    for item in args.items:
        code, count = item.split("=")
        pieces[code] = pieces.get(code, 0) + int(count)
    quantities = {code: packs_needed(code, count) for code, count in pieces.items()}
    quote = current_quote(quantities, args.delivery)
    receipt = issue_receipt(quantities, args.delivery, tuple(args.copies), quote)
    return "\n".join([*packing_list(quantities), receipt])


if __name__ == "__main__":
    sys.stdout.write(shop(sys.argv[1:]) + "\n")
