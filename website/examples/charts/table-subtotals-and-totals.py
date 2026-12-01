import pandas as pd
from great_tables import GT, loc, style, vals

COLUMNS = ["Program", "Site", "Meals"]


def load_data():
    return [
        ("School", "Pine", 160),
        ("School", "Maple", 140),
        ("School", "Oak", 120),
        ("Community", "Willow", 110),
        ("Community", "Elm", 100),
        ("Community", "Cedar", 80),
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


def titled(table: GT) -> GT:
    return warm_editorial_table(
        table.tab_header(
            title="Meals served by program", subtitle="Meals per week at six sites"
        ).tab_source_note("Source: illustrative meal counts.")
    )


def total_meals(frame: pd.DataFrame) -> pd.Series:
    return frame[["meals"]].sum()


def make_before(data) -> GT:
    rows = []
    for program in dict.fromkeys(row[0] for row in data):
        group = [row for row in data if row[0] == program]
        rows.extend((site, meals) for _, site, meals in group)
        rows.append((f"{program} subtotal", sum(row[2] for row in group)))
    rows.append(("All programs", sum(row[2] for row in data)))
    frame = pd.DataFrame(rows, columns=["site", "meals"])
    return titled(GT(frame, rowname_col="site").cols_label(meals="Meals"))


def make_after(data) -> GT:
    frame = pd.DataFrame(data, columns=["program", "site", "meals"])
    return titled(
        GT(frame, rowname_col="site", groupname_col="program")
        .cols_label(meals="Meals")
        .summary_rows(fns={"Subtotal": total_meals}, fmt=vals.fmt_integer)
        .grand_summary_rows(fns={"All programs": total_meals}, fmt=vals.fmt_integer)
        .tab_style(style=style.text(weight="bold"), locations=loc.summary())
        .tab_style(style=style.text(weight="bold"), locations=loc.grand_summary())
    )


EXAMPLE = {
    "source": "Illustrative meal counts from six sites in two programs.",
    "question": "How many meals did each program serve, and what was the combined total?",
    "book": {"quote": "group column summaries that are not visually distinct", "page": 180},
    "before": {
        "caption": "The subtotal and total rows look like site rows, so readers must read "
        "every label to find them.",
        "summary": "School sites served 420 meals, community sites served 290, and all "
        "sites served 710.",
    },
    "after": {
        "caption": "Each program ends with a bold subtotal below a heavier rule. The overall "
        "total occupies the last row.",
        "summary": "School sites served 420 meals, community sites served 290, and all "
        "sites served 710.",
    },
}
