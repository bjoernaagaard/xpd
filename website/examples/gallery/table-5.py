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
    return [
        ("Coastal", "Harbor", 112, 18),
        ("Coastal", "Pier", None, None),
        ("Coastal", "Dunes", 94, 13),
        ("Inland", "Ridge", 86, 15),
        ("Inland", "Grove", 106, 17),
        ("Inland", "Vale", 91, 14),
    ]


def make_before(data):
    rows = []
    for region, site, estimate, _ in data:
        if site == "Ridge":
            rows.append(("Continued", ""))
        rows.append((site, "" if estimate is None else str(estimate)))
    frame = pd.DataFrame(rows, columns=["Site", "Savings"])
    return (
        warm_editorial_table(GT(frame))
        .tab_header(title="Winter electricity savings")
        .tab_options(
            data_row_padding="1px",
            data_row_padding_horizontal="2px",
            column_labels_padding="1px",
            column_labels_padding_horizontal="2px",
        )
        .tab_source_note("Occupied retrofitted homes. Estimated change in monthly kWh per home.")
    )


def make_after(data):
    rows = [
        (
            region,
            site,
            "Pooled with Harbor" if estimate is None else str(estimate),
            "Same estimate"
            if estimate is None
            else f"{estimate - 1.96 * error:.0f} to {estimate + 1.96 * error:.0f}",
        )
        for region, site, estimate, error in data
    ]
    frame = pd.DataFrame(rows, columns=["Region", "Site", "kWh saved", "95% interval"])
    frame["Region"] = frame["Region"].map(
        {
            "Coastal": "Coastal · Monthly savings (kWh)",
            "Inland": "Inland (continued) · Monthly savings (kWh)",
        }
    )
    return (
        warm_editorial_table(GT(frame, groupname_col="Region", rowname_col="Site"))
        .tab_header(
            title="Winter electricity savings",
            subtitle="Estimated monthly kWh saved per occupied retrofitted home",
        )
        .tab_stubhead(label="Site")
        .cols_align("right", columns=["kWh saved", "95% interval"])
        .tab_options(data_row_padding="8px", data_row_padding_horizontal="14px")
        .tab_source_note(
            "Harbor and Pier share one estimate. Intervals are two-sided 95% normal confidence intervals."
        )
    )


EXAMPLE = {
    "kind": "table",
    "source": "Illustrative evaluation of a home energy retrofit program.",
    "before": {"summary": "Site estimates summarize winter electricity savings."},
    "after": {
        "summary": "Shared estimates and confidence intervals distinguish pooled sites from "
        "individual sites."
    },
    "principles": {
        "continued-table-context": {
            "question": "What does the continued section measure?",
            "book": {
                "quote": "repeat the table number and column headings on each page",
                "page": 84,
            },
            "before": {
                "caption": "Continued interrupts the rows "
                "without naming the region, "
                "measure or unit."
            },
            "after": {
                "caption": "The continuation heading repeats "
                "monthly savings in kWh and names "
                "the inland region."
            },
        },
        "show-shared-table-cells": {
            "question": "Does the blank beside Pier mean zero savings?",
            "book": {"quote": "always placed at the left of the entries", "page": 246},
            "before": {"caption": "Pier has an empty cell below the Harbor estimate."},
            "after": {
                "caption": "Pier explicitly refers to the pooled Harbor estimate and interval."
            },
        },
        "table-headnote-for-reading-context": {
            "question": "Which homes and period does the estimate describe?",
            "book": {"quote": "universe qualification is identical for all tables.", "page": 40},
            "before": {
                "caption": "The population and monthly unit appear only below the last row."
            },
            "after": {
                "caption": "A headnote above the "
                "columns states the "
                "monthly unit and "
                "eligible homes."
            },
        },
        "table-spacing-and-fit": {
            "question": "Can readers follow figures across a row?",
            "book": {"quote": "white space between the columns of data is too narrow", "page": 147},
            "before": {
                "caption": "Minimal cell padding squeezes the labels against the estimates."
            },
            "after": {
                "caption": "Larger horizontal and vertical padding separates sites and estimates."
            },
        },
        "present-model-inference": {
            "question": "How uncertain are the estimated savings?",
            "book": {"quote": "it is difficult to perform tests other than", "page": 240},
            "before": {"caption": "Each site has only a point estimate."},
            "after": {
                "caption": "An adjacent column gives a "
                "two-sided 95 percent interval "
                "and a note names the method."
            },
        },
    },
}
