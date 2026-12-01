import pandas as pd
from great_tables import GT, loc, style

COLUMNS = ["Branch", "Visits", "Loans", "New members"]
FIELDS = ["branch", "visits", "loans", "members"]


def load_data():
    return [
        ("Central library", 111_417, 71_110, 1_711),
        ("Harbor branch", 48_902, 39_866, 908),
        ("Mill Road branch", 36_480, 28_609, 640),
        ("Hillside branch", 11_171, 10_117, 111),
        ("Station kiosk", 7_111, 4_117, 71),
    ]


def value_table(data):
    return {"columns": COLUMNS, "rows": [list(row) for row in data]}


def warm_editorial_table(table: GT) -> GT:
    return (
        table.opt_align_table_header(align="left")
        .tab_options(
            table_background_color="#FFF7ED",
            table_font_color="#1C1917",
            table_font_size="15px",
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
            stub_border_style="none",
            source_notes_font_size="12px",
        )
        .tab_style(style=style.text(color="#57534E"), locations=loc.subtitle())
        .tab_style(style=style.text(color="#57534E"), locations=loc.source_notes())
    )


def library_table(data, figures: str) -> GT:
    frame = pd.DataFrame(data, columns=FIELDS)
    numeric = ["visits", "loans", "members"]
    return warm_editorial_table(
        GT(frame, rowname_col="branch")
        .tab_header(
            title="Library use by branch",
            subtitle="Counts for the year, with new members who joined at each branch",
        )
        .cols_label(visits="Visits", loans="Loans", members="New members")
        .fmt_integer(columns=numeric)
        .cols_align(align="right", columns=numeric)
        .opt_table_font(font=["Inter", "Noto Sans", "system-ui", "sans-serif"])
        .tab_style(
            style=style.css(f"font-variant-numeric: {figures};"),
            locations=loc.body(columns=numeric),
        )
        .tab_source_note("Source: illustrative library counts.")
    )


def make_before(data) -> GT:
    return library_table(data, "proportional-nums")


def make_after(data) -> GT:
    return library_table(data, "tabular-nums")


EXAMPLE = {
    "source": "Illustrative yearly visits, loans and new members for five library branches.",
    "question": "Which branch had the most loans for each visit?",
    "book": {"quote": "so that columns of numbers will line up", "page": 82},
    "before": {
        "caption": "Proportional figures give the digit one less width than the others, so the "
        "thousands and hundreds drift out of line down each column.",
        "summary": "The central library had 111,417 visits and 71,110 loans.",
    },
    "after": {
        "caption": "Tabular figures give every digit the same width, so each place "
        "value lines up down the column.",
        "summary": "The central library had 111,417 visits and 71,110 loans.",
    },
}
