import pandas as pd
from great_tables import GT, loc, style

COLUMNS = ["Fulfillment method", "Orders received", "Orders dispatched", "Net change"]
FIELDS = ["method", "received", "dispatched", "change"]


def load_data():
    return [
        ("Standard home delivery", 182, 176, 6),
        ("Next business day delivery", 97, 99, -2),
        ("Scheduled collection point", 153, 141, 12),
        ("Same day bicycle delivery", 45, 49, -4),
        ("Local warehouse pickup", 63, 63, 0),
    ]


def value_table(data):
    return {"columns": COLUMNS, "rows": [list(row) for row in data]}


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


def order_table(data) -> GT:
    frame = pd.DataFrame(data, columns=FIELDS)
    return warm_editorial_table(
        GT(frame, rowname_col="method")
        .tab_header(
            title="Daily orders by fulfillment method",
            subtitle="Orders per day, with received minus dispatched as the net change",
        )
        .tab_spanner(label="Orders", columns=["received", "dispatched"])
        .cols_label(received="Received", dispatched="Dispatched", change="Net change")
        .fmt_integer(columns="change", force_sign=True)
        .tab_source_note("Source: illustrative fulfillment counts.")
    )


def make_before(data) -> GT:
    return order_table(data).tab_options(
        data_row_padding="1px",
        data_row_padding_horizontal="2px",
        column_labels_padding="1px",
        column_labels_padding_horizontal="2px",
    )


def make_after(data) -> GT:
    return order_table(data).tab_options(data_row_padding="8px", data_row_padding_horizontal="14px")


EXAMPLE = {
    "source": "Illustrative daily orders and dispatches for five fulfillment methods.",
    "question": "Which fulfillment methods received more orders than they dispatched?",
    "book": {"quote": "white space between the columns of data is too narrow", "page": 147},
    "before": {
        "caption": "Two pixels of padding leave the counts of adjacent columns nearly "
        "touching, and the rows crowd each other.",
        "summary": "Standard home delivery added six orders and scheduled collection point "
        "added 12.",
    },
    "after": {
        "caption": "Wider padding separates the columns, and taller rows separate their entries.",
        "summary": "Standard home delivery added six orders and scheduled collection point "
        "added 12.",
    },
}
