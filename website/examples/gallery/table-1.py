import pandas as pd
from great_tables import GT, loc, style


def warm_editorial_table(table: GT) -> GT:
    return (
        table.opt_table_font(font=["Inter", "system-ui", "sans-serif"])
        .opt_align_table_header(align="left")
        .tab_options(
            table_background_color="#FFF7ED",
            table_font_color="#1C1917",
            table_font_size="14px",
            table_border_top_style="none",
            table_border_bottom_color="#E7DDD2",
            heading_title_font_size="18px",
            heading_subtitle_font_size="13px",
            heading_border_bottom_style="none",
            column_labels_font_weight="600",
            column_labels_border_top_style="none",
            column_labels_border_bottom_color="#1C1917",
            column_labels_border_bottom_width="1px",
            column_labels_vlines_style="none",
            table_body_hlines_color="#E7DDD2",
            table_body_vlines_style="none",
            table_body_border_bottom_color="#E7DDD2",
            row_group_font_weight="600",
            row_group_border_top_color="#E7DDD2",
            row_group_border_bottom_color="#E7DDD2",
            stub_border_style="none",
            summary_row_border_color="#1C1917",
            grand_summary_row_border_color="#1C1917",
            source_notes_font_size="12px",
        )
        .tab_style(
            style=style.text(font="Georgia, 'Times New Roman', serif", weight="600"),
            locations=loc.title(),
        )
        .tab_style(style=style.text(color="#57534E"), locations=loc.subtitle())
        .tab_style(style=style.text(color="#57534E"), locations=loc.source_notes())
    )


def load_data():
    return [("Alder", 132.4), ("Birch", 824.15), ("Harbor", 1680.03), ("West", 415)]


def repair_table(rows):
    frame = pd.DataFrame(rows, columns=["Branch", "Cost"])
    return warm_editorial_table(GT(frame).tab_header(title="June branch repairs"))


def make_before(data):
    rows = [
        (branch + {"Alder": "²", "Harbor": "¹"}.get(branch, ""), str(cost)) for branch, cost in data
    ]
    rows.append(("Total", str(sum(cost for _, cost in data))))
    return (
        repair_table(rows)
        .cols_align("left")
        .tab_source_note("1 Includes estimated labor. 2 Includes estimated parts.")
    )


def make_after(data):
    rows = [
        (branch + {"Harbor": " [a]", "Alder": " [b]"}.get(branch, ""), f"{cost:,.2f}")
        for branch, cost in sorted(data, key=lambda row: -row[1])
    ]
    rows.append(("Total", f"{sum(cost for _, cost in data):,.2f}"))
    return (
        repair_table(rows)
        .cols_label(Cost="Cost (USD)")
        .cols_align("right", columns="Cost")
        .tab_style(style=style.text(weight="bold"), locations=loc.body(rows=[len(data)]))
        .tab_source_note("[a] Harbor includes estimated labor. [b] Alder includes estimated parts.")
    )


EXAMPLE = {
    "kind": "table",
    "source": "Illustrative June repair invoices from four branch libraries.",
    "before": {"summary": "Four libraries report repair costs, including two estimated invoices."},
    "after": {"summary": "Harbor accounts for the largest repair bill."},
    "principles": {
        "order": {
            "question": "Which branch had the largest repair bill?",
            "book": {"quote": "ordering by content or by data values", "page": 178, "line": 7149},
            "before": {"caption": "Alphabetical branch order buries Harbor in the third row."},
            "after": {"caption": "Descending cost puts Harbor first."},
        },
        "display-value-format": {
            "question": "What currency do the bills use?",
            "book": {"quote": "if several values presented are less than 0.10", "page": 72},
            "before": {"caption": "Cost gives no currency and drops trailing zeros."},
            "after": {"caption": "The heading names USD and every bill shows cents."},
        },
        "table-alignment-and-precision": {
            "question": "How easily can readers compare bills?",
            "book": {
                "quote": "Arrange the type to facilitate comparisons",
                "page": 178,
                "line": 7130,
            },
            "before": {"caption": "Left-aligned amounts use different decimal precision."},
            "after": {"caption": "Two decimal places and a common right edge align the cents."},
        },
        "table-note-navigation": {
            "question": "Which branches have estimated costs?",
            "book": {
                "quote": "label them with different symbols or letters rather than numbers",
                "page": 87,
            },
            "before": {
                "caption": "Superscripts appear in reverse order and the notes omit branch names."
            },
            "after": {"caption": "Lettered notes follow row order and name each branch."},
        },
        "table-subtotals-and-totals": {
            "question": "Where does the combined bill appear?",
            "book": {"quote": "group column summaries that are not visually distinct", "page": 180},
            "before": {"caption": "The total has the same weight as a branch invoice."},
            "after": {"caption": "Bold type distinguishes the total from individual bills."},
        },
    },
}
