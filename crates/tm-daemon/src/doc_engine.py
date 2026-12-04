#!/usr/bin/env python3
"""Taskmaster Document & Presentation Engine.

Supports:
  - create_pptx : Designer-grade 16:9 widescreen decks with 6 curated themes,
                  11 layouts, KPI cards, styled tables, timelines & matplotlib charts.
  - create_docx : Executive-grade Word documents with callout boxes, KPI strips,
                  styled tables, matplotlib charts, running headers & page numbers.
  - inspect     : Structured inspection of uploaded/local .pptx, .docx, .pdf, .xlsx, .md, .txt.
  - edit_pptx   : Format- & theme-preserving edits on uploaded or generated .pptx files.
  - edit_docx   : Style- & format-preserving edits on uploaded or generated .docx files.

Invoked by tm-daemon with: doc_engine.py <command> <json_args_file>
Prints a single JSON result object on stdout.
"""

import copy
import io
import json
import os
import re
import sys
import traceback
from pathlib import Path

# ---------------------------------------------------------------------------
# Color & theme helpers
# ---------------------------------------------------------------------------

PPTX_THEMES = {
    "midnight": {
        "bg": "#0F172A",
        "surface": "#1E293B",
        "surface_alt": "#263348",
        "border": "#334155",
        "primary": "#6366F1",
        "accent": "#38BDF8",
        "text": "#F8FAFC",
        "muted": "#94A3B8",
        "on_primary": "#FFFFFF",
        "font": "Lato",
        "title_font": "Lato",
        "dark": True,
    },
    "editorial": {
        "bg": "#FAF7F2",
        "surface": "#F1ECE3",
        "surface_alt": "#E7DFD3",
        "border": "#DDD4C6",
        "primary": "#1C1917",
        "accent": "#C2410C",
        "text": "#1C1917",
        "muted": "#78716C",
        "on_primary": "#FAF7F2",
        "font": "Lato",
        "title_font": "Liberation Serif",
        "dark": False,
    },
    "forest": {
        "bg": "#0B1F1A",
        "surface": "#132E27",
        "surface_alt": "#1A3D34",
        "border": "#245246",
        "primary": "#34D399",
        "accent": "#FBBF24",
        "text": "#F0FDF4",
        "muted": "#A7F3D0",
        "on_primary": "#062018",
        "font": "Lato",
        "title_font": "Lato",
        "dark": True,
    },
    "minimal": {
        "bg": "#FFFFFF",
        "surface": "#F4F4F5",
        "surface_alt": "#E4E4E7",
        "border": "#E4E4E7",
        "primary": "#18181B",
        "accent": "#2563EB",
        "text": "#09090B",
        "muted": "#71717A",
        "on_primary": "#FFFFFF",
        "font": "Lato",
        "title_font": "Lato",
        "dark": False,
    },
    "lofi": {
        "bg": "#1A1423",
        "surface": "#261E33",
        "surface_alt": "#322743",
        "border": "#423457",
        "primary": "#F59E0B",
        "accent": "#FB7185",
        "text": "#FDF4E7",
        "muted": "#C4B5C9",
        "on_primary": "#1A1423",
        "font": "Lato",
        "title_font": "Lato",
        "dark": True,
    },
    "corporate": {
        "bg": "#F8FAFC",
        "surface": "#FFFFFF",
        "surface_alt": "#EEF2F6",
        "border": "#CBD5E1",
        "primary": "#0F2B46",
        "accent": "#0284C7",
        "text": "#0F172A",
        "muted": "#64748B",
        "on_primary": "#FFFFFF",
        "font": "Lato",
        "title_font": "Lato",
        "dark": False,
    },
}

DOCX_THEMES = {
    "executive": {
        "primary": "#0F2B46",
        "accent": "#0284C7",
        "text": "#1E293B",
        "muted": "#64748B",
        "surface": "#F1F5F9",
        "border": "#CBD5E1",
        "font": "Lato",
    },
    "editorial": {
        "primary": "#1C1917",
        "accent": "#C2410C",
        "text": "#292524",
        "muted": "#78716C",
        "surface": "#F5F0E8",
        "border": "#D6CEC2",
        "font": "Lato",
    },
    "technical": {
        "primary": "#0F172A",
        "accent": "#4F46E5",
        "text": "#1E293B",
        "muted": "#64748B",
        "surface": "#EEF2FF",
        "border": "#C7D2FE",
        "font": "Lato",
    },
    "forest": {
        "primary": "#064E3B",
        "accent": "#B45309",
        "text": "#1F2937",
        "muted": "#4B5563",
        "surface": "#ECFDF5",
        "border": "#A7F3D0",
        "font": "Lato",
    },
    "minimal": {
        "primary": "#111827",
        "accent": "#374151",
        "text": "#1F2937",
        "muted": "#6B7280",
        "surface": "#F4F4F5",
        "border": "#E4E4E7",
        "font": "Lato",
    },
}


def clean_hex(val, fallback="#2563EB"):
    if not isinstance(val, str):
        return fallback
    s = val.strip().lstrip("#")
    if len(s) == 3:
        s = "".join(c * 2 for c in s)
    if len(s) == 6 and all(c in "0123456789abcdefABCDEF" for c in s):
        return "#" + s.upper()
    return fallback


def hex_to_rgb_tuple(h):
    h = clean_hex(h).lstrip("#")
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))


def _blend_hex(hex_a, hex_b, weight_b):
    r1, g1, b1 = hex_to_rgb_tuple(hex_a)
    r2, g2, b2 = hex_to_rgb_tuple(hex_b)
    w = max(0.0, min(1.0, float(weight_b)))
    r = int(round(r1 * (1.0 - w) + r2 * w))
    g = int(round(g1 * (1.0 - w) + g2 * w))
    b = int(round(b1 * (1.0 - w) + b2 * w))
    return f"#{r:02X}{g:02X}{b:02X}"


def _parse_json_spec(raw):
    if isinstance(raw, str):
        s = raw.strip()
        if s.startswith("{") and s.endswith("}"):
            try:
                parsed = json.loads(s)
                if isinstance(parsed, dict):
                    return parsed
            except Exception:
                pass
    return raw


def resolve_pptx_theme(theme_spec):
    theme_spec = _parse_json_spec(theme_spec)
    if isinstance(theme_spec, str):
        base = dict(PPTX_THEMES.get(theme_spec.lower().strip(), PPTX_THEMES["midnight"]))
        return base
    if isinstance(theme_spec, dict):
        name = str(theme_spec.get("name", "midnight")).lower().strip()
        base = dict(PPTX_THEMES.get(name, PPTX_THEMES["midnight"]))
        for k in ("bg", "surface", "surface_alt", "border", "primary", "accent", "text", "muted", "on_primary"):
            if k in theme_spec and theme_spec[k]:
                base[k] = clean_hex(theme_spec[k], base[k])
        for k in ("font", "title_font"):
            if k in theme_spec and theme_spec[k]:
                base[k] = str(theme_spec[k])
        return base
    return dict(PPTX_THEMES["midnight"])


def resolve_docx_theme(theme_spec):
    theme_spec = _parse_json_spec(theme_spec)
    if isinstance(theme_spec, str):
        return dict(DOCX_THEMES.get(theme_spec.lower().strip(), DOCX_THEMES["executive"]))
    if isinstance(theme_spec, dict):
        name = str(theme_spec.get("name", "executive")).lower().strip()
        base = dict(DOCX_THEMES.get(name, DOCX_THEMES["executive"]))
        for k in ("primary", "accent", "text", "muted", "surface", "border"):
            if k in theme_spec and theme_spec[k]:
                base[k] = clean_hex(theme_spec[k], base[k])
        if theme_spec.get("font"):
            base["font"] = str(theme_spec["font"])
        return base
    return dict(DOCX_THEMES["executive"])


# ---------------------------------------------------------------------------
# Matplotlib chart renderer (transparent, theme-matched, crisp 240 DPI PNG)
# ---------------------------------------------------------------------------

def render_chart_png(chart_spec, theme, dark_mode=False, figsize=(6.8, 4.3)):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import numpy as np

    ctype = str(chart_spec.get("type", "bar")).lower().strip()
    labels = [str(x) for x in (chart_spec.get("labels") or [])]
    series = chart_spec.get("series") or []
    values = chart_spec.get("values") or []
    title = str(chart_spec.get("title") or "").strip()
    unit = str(chart_spec.get("unit") or "").strip()

    if not series and values:
        series = [{"name": chart_spec.get("series_name") or "", "values": values}]
    if not labels and series:
        labels = [str(i + 1) for i in range(len(series[0].get("values") or []))]

    palette = [
        theme["primary"],
        theme["accent"],
        _blend_hex(theme["primary"], theme["accent"], 0.5),
        _blend_hex(theme["primary"], theme["text"], 0.35),
        _blend_hex(theme["accent"], theme["bg"], 0.30),
        theme["muted"],
    ]
    text_col = theme["text"]
    muted_col = theme["muted"]
    grid_col = theme.get("border", "#CBD5E1")

    fig, ax = plt.subplots(figsize=figsize, dpi=240)
    fig.patch.set_alpha(0.0)
    ax.set_facecolor("none")

    plt.rcParams["font.sans-serif"] = ["Lato", "DejaVu Sans", "Liberation Sans"]

    if ctype in ("pie", "donut"):
        vals = [float(v) for v in (series[0].get("values") if series else [])]
        if not vals:
            vals = [1.0]
            labels = ["Data"]
        wedgeprops = {"edgecolor": theme.get("bg", "#FFFFFF"), "linewidth": 2}
        if ctype == "donut":
            wedgeprops["width"] = 0.44
        wedges, texts, autotexts = ax.pie(
            vals,
            labels=labels,
            autopct="%1.0f%%",
            startangle=140,
            colors=palette[: len(vals)],
            wedgeprops=wedgeprops,
            pctdistance=0.76 if ctype == "donut" else 0.62,
            textprops={"color": text_col, "fontsize": 10},
        )
        for at in autotexts:
            at.set_color("#FFFFFF" if dark_mode else text_col)
            at.set_fontweight("bold")
            at.set_fontsize(9.5)
        ax.axis("equal")
    elif ctype == "hbar":
        y = np.arange(len(labels))
        n = max(1, len(series))
        h = 0.68 / n
        for idx, s in enumerate(series):
            vals = [float(v) for v in (s.get("values") or [])]
            offset = (idx - (n - 1) / 2.0) * h
            bars = ax.barh(
                y + offset,
                vals,
                height=h * 0.9,
                label=s.get("name") or None,
                color=palette[idx % len(palette)],
                edgecolor="none",
                alpha=0.95,
            )
            for b in bars:
                w = b.get_width()
                lbl = f"{w:g}{unit}"
                ax.text(
                    w + (max(vals) * 0.02 if vals else 0.2),
                    b.get_y() + b.get_height() / 2,
                    lbl,
                    va="center",
                    ha="left",
                    color=text_col,
                    fontsize=9,
                    fontweight="bold",
                )
        ax.set_yticks(y)
        ax.set_yticklabels(labels, color=text_col, fontsize=10)
        ax.invert_yaxis()
        ax.xaxis.grid(True, linestyle="--", alpha=0.35, color=grid_col)
        ax.set_axisbelow(True)
        for spine in ("top", "right", "bottom"):
            ax.spines[spine].set_visible(False)
        ax.spines["left"].set_color(grid_col)
        ax.tick_params(axis="x", colors=muted_col, labelsize=9)
        ax.tick_params(axis="y", length=0)
    elif ctype == "line":
        x = np.arange(len(labels))
        for idx, s in enumerate(series):
            vals = [float(v) for v in (s.get("values") or [])]
            col = palette[idx % len(palette)]
            ax.plot(
                x[: len(vals)],
                vals,
                marker="o",
                linewidth=2.8,
                markersize=7,
                label=s.get("name") or None,
                color=col,
            )
            if len(series) == 1:
                ax.fill_between(x[: len(vals)], vals, alpha=0.14, color=col)
            for xi, yi in zip(x[: len(vals)], vals):
                ax.annotate(
                    f"{yi:g}{unit}",
                    (xi, yi),
                    textcoords="offset points",
                    xytext=(0, 8),
                    ha="center",
                    color=text_col,
                    fontsize=8.5,
                    fontweight="bold",
                )
        ax.set_xticks(x)
        ax.set_xticklabels(labels, color=text_col, fontsize=9.5)
        ax.yaxis.grid(True, linestyle="--", alpha=0.35, color=grid_col)
        ax.set_axisbelow(True)
        for spine in ("top", "right"):
            ax.spines[spine].set_visible(False)
        ax.spines["left"].set_color(grid_col)
        ax.spines["bottom"].set_color(grid_col)
        ax.tick_params(axis="y", colors=muted_col, labelsize=9)
    else:  # default: bar
        x = np.arange(len(labels))
        n = max(1, len(series))
        w = 0.66 / n
        for idx, s in enumerate(series):
            vals = [float(v) for v in (s.get("values") or [])]
            offset = (idx - (n - 1) / 2.0) * w
            bars = ax.bar(
                x[: len(vals)] + offset,
                vals,
                width=w * 0.9,
                label=s.get("name") or None,
                color=palette[idx % len(palette)],
                edgecolor="none",
                alpha=0.95,
            )
            for b in bars:
                h = b.get_height()
                ax.text(
                    b.get_x() + b.get_width() / 2,
                    h + (max(vals) * 0.025 if vals else 0.2),
                    f"{h:g}{unit}",
                    ha="center",
                    va="bottom",
                    color=text_col,
                    fontsize=9,
                    fontweight="bold",
                )
        ax.set_xticks(x)
        ax.set_xticklabels(labels, color=text_col, fontsize=9.5)
        ax.yaxis.grid(True, linestyle="--", alpha=0.35, color=grid_col)
        ax.set_axisbelow(True)
        for spine in ("top", "right"):
            ax.spines[spine].set_visible(False)
        ax.spines["left"].set_color(grid_col)
        ax.spines["bottom"].set_color(grid_col)
        ax.tick_params(axis="y", colors=muted_col, labelsize=9)

    if len(series) > 1 and any(s.get("name") for s in series):
        leg = ax.legend(frameon=False, fontsize=9, loc="upper right")
        for t in leg.get_texts():
            t.set_color(text_col)

    if title:
        ax.set_title(title, color=text_col, fontsize=12, fontweight="bold", pad=12, loc="left")

    fig.tight_layout(pad=0.8)
    buf = io.BytesIO()
    fig.savefig(buf, format="png", transparent=True, dpi=240)
    plt.close(fig)
    buf.seek(0)
    return buf


# ---------------------------------------------------------------------------
# PPTX Creation Engine
# ---------------------------------------------------------------------------

def _pptx_rgb(hex_color):
    from pptx.dml.color import RGBColor
    r, g, b = hex_to_rgb_tuple(hex_color)
    return RGBColor(r, g, b)


def _set_slide_bg(slide, hex_color):
    bg = slide.background
    fill = bg.fill
    fill.solid()
    fill.fore_color.rgb = _pptx_rgb(hex_color)


def _add_rect(slide, left, top, width, height, fill_hex, border_hex=None, border_pt=0.75, rounded=False):
    from pptx.enum.shapes import MSO_SHAPE
    from pptx.util import Inches, Pt

    stype = MSO_SHAPE.ROUNDED_RECTANGLE if rounded else MSO_SHAPE.RECTANGLE
    shape = slide.shapes.add_shape(stype, Inches(left), Inches(top), Inches(width), Inches(height))
    if rounded:
        try:
            shape.adjustments[0] = 0.06
        except Exception:
            pass
    shape.fill.solid()
    shape.fill.fore_color.rgb = _pptx_rgb(fill_hex)
    if border_hex:
        shape.line.color.rgb = _pptx_rgb(border_hex)
        shape.line.width = Pt(border_pt)
    else:
        shape.line.fill.background()
    return shape


def _add_oval(slide, left, top, size, fill_hex):
    from pptx.enum.shapes import MSO_SHAPE
    from pptx.util import Inches

    shape = slide.shapes.add_shape(MSO_SHAPE.OVAL, Inches(left), Inches(top), Inches(size), Inches(size))
    shape.fill.solid()
    shape.fill.fore_color.rgb = _pptx_rgb(fill_hex)
    shape.line.fill.background()
    return shape


def _write_rich_runs(p, text, font_name, font_size_pt, color_hex, bold_default=False):
    from pptx.util import Pt

    # Support inline **bold** and *italic* segments cleanly.
    parts = re.split(r"(\*\*[^*]+\*\*|\*[^*]+\*)", str(text))
    wrote = False
    for part in parts:
        if not part:
            continue
        is_bold = bold_default
        is_italic = False
        content = part
        if part.startswith("**") and part.endswith("**") and len(part) > 4:
            content = part[2:-2]
            is_bold = True
        elif part.startswith("*") and part.endswith("*") and len(part) > 2:
            content = part[1:-1]
            is_italic = True
        run = p.add_run()
        run.text = content
        run.font.name = font_name
        run.font.size = Pt(font_size_pt)
        run.font.bold = is_bold
        run.font.italic = is_italic
        run.font.color.rgb = _pptx_rgb(color_hex)
        wrote = True
    if not wrote:
        run = p.add_run()
        run.text = ""


def _add_textbox(
    slide,
    left,
    top,
    width,
    height,
    text,
    font_name="Lato",
    font_size=14,
    color_hex="#FFFFFF",
    bold=False,
    align="left",
    line_spacing=1.2,
    valign="top",
):
    from pptx.enum.text import MSO_ANCHOR, PP_ALIGN
    from pptx.util import Inches

    box = slide.shapes.add_textbox(Inches(left), Inches(top), Inches(width), Inches(height))
    tf = box.text_frame
    tf.word_wrap = True
    tf.margin_left = Inches(0.04)
    tf.margin_right = Inches(0.04)
    tf.margin_top = Inches(0.02)
    tf.margin_bottom = Inches(0.02)
    tf.vertical_anchor = {
        "middle": MSO_ANCHOR.MIDDLE,
        "bottom": MSO_ANCHOR.BOTTOM,
    }.get(valign, MSO_ANCHOR.TOP)

    align_enum = {
        "center": PP_ALIGN.CENTER,
        "right": PP_ALIGN.RIGHT,
    }.get(align, PP_ALIGN.LEFT)

    lines = str(text).split("\n")
    for idx, line in enumerate(lines):
        p = tf.paragraphs[0] if idx == 0 else tf.add_paragraph()
        p.alignment = align_enum
        p.line_spacing = line_spacing
        _write_rich_runs(p, line, font_name, font_size, color_hex, bold_default=bold)
    return box


def _add_bullet_list(
    slide,
    left,
    top,
    width,
    height,
    items,
    theme,
    font_size=14.5,
    space_after=10,
    marker="▸ ",
):
    from pptx.util import Inches, Pt

    box = slide.shapes.add_textbox(Inches(left), Inches(top), Inches(width), Inches(height))
    tf = box.text_frame
    tf.word_wrap = True
    tf.margin_left = Inches(0.04)
    tf.margin_right = Inches(0.04)
    tf.margin_top = Inches(0.02)
    tf.margin_bottom = Inches(0.02)

    clean_items = [str(x).strip() for x in (items or []) if str(x).strip()]
    # Auto-scale font down gently if many items so text never overflows the slide.
    adj_size = font_size
    if len(clean_items) >= 6:
        adj_size = min(font_size, 13.0)
    if len(clean_items) >= 8:
        adj_size = min(font_size, 11.5)

    for idx, raw in enumerate(clean_items):
        p = tf.paragraphs[0] if idx == 0 else tf.add_paragraph()
        p.space_after = Pt(space_after if len(clean_items) <= 5 else max(5, space_after - 3))
        p.line_spacing = 1.22
        m = p.add_run()
        m.text = marker
        m.font.name = theme["font"]
        m.font.size = Pt(adj_size)
        m.font.bold = True
        m.font.color.rgb = _pptx_rgb(theme["accent"])
        _write_rich_runs(p, raw, theme["font"], adj_size, theme["text"], bold_default=False)
    return box


def _add_slide_chrome(slide, spec, theme, deck_title, slide_num, total_slides):
    kicker = str(spec.get("kicker") or "").strip().upper()
    title = str(spec.get("title") or "").strip()
    subtitle = str(spec.get("subtitle") or "").strip()

    # Thin top accent bar
    _add_rect(slide, 0.0, 0.0, 13.333, 0.07, theme["primary"])

    y = 0.40
    if kicker:
        _add_textbox(
            slide, 0.70, y, 11.9, 0.28, kicker,
            font_name=theme["font"], font_size=10.5, color_hex=theme["accent"], bold=True,
        )
        y += 0.28

    if title:
        title_size = 28 if len(title) <= 46 else 24
        _add_textbox(
            slide, 0.70, y, 11.9, 0.56, title,
            font_name=theme["title_font"], font_size=title_size, color_hex=theme["text"], bold=True,
        )
        y += 0.58

    if subtitle:
        _add_textbox(
            slide, 0.70, y, 11.9, 0.38, subtitle,
            font_name=theme["font"], font_size=13.5, color_hex=theme["muted"],
        )
        y += 0.42

    # Subtle divider line
    _add_rect(slide, 0.70, y + 0.04, 11.93, 0.015, theme["border"])

    # Footer
    _add_textbox(
        slide, 0.70, 7.05, 9.5, 0.28, deck_title,
        font_name=theme["font"], font_size=9.5, color_hex=theme["muted"],
    )
    _add_textbox(
        slide, 11.4, 7.05, 1.23, 0.28, f"{slide_num} / {total_slides}",
        font_name=theme["font"], font_size=9.5, color_hex=theme["muted"], align="right",
    )
    return y + 0.22


def render_styled_slide(prs, spec, theme, deck_title, slide_num, total_slides):
    from pptx.util import Inches, Pt

    blank_layout = prs.slide_layouts[6] if len(prs.slide_layouts) > 6 else prs.slide_layouts[-1]
    slide = prs.slides.add_slide(blank_layout)
    _set_slide_bg(slide, theme["bg"])

    layout = str(spec.get("layout") or "").lower().strip()
    if not layout:
        # Infer richest matching layout from fields present.
        if slide_num == 1 and not spec.get("bullets") and not spec.get("cards") and not spec.get("chart"):
            layout = "hero"
        elif spec.get("chart"):
            layout = "chart"
        elif spec.get("table"):
            layout = "table"
        elif spec.get("stats"):
            layout = "stats"
        elif spec.get("timeline") or spec.get("steps"):
            layout = "timeline"
        elif spec.get("cards"):
            layout = "cards"
        elif spec.get("left") or spec.get("right") or spec.get("left_bullets"):
            layout = "two_column"
        elif spec.get("quote"):
            layout = "quote"
        else:
            layout = "bullets"

    # ---------------- HERO / TITLE ----------------
    if layout in ("hero", "title"):
        # Asymmetric right geometric accent stack
        _add_rect(slide, 9.35, 0.0, 3.983, 7.5, theme["surface"])
        _add_rect(slide, 9.35, 0.0, 0.12, 7.5, theme["primary"])
        _add_rect(slide, 10.1, 1.4, 2.5, 0.10, theme["accent"])
        _add_rect(slide, 10.1, 1.7, 1.6, 0.08, theme["primary"])
        _add_rect(slide, 10.1, 5.4, 2.5, 1.3, theme["surface_alt"], border_hex=theme["border"], rounded=True)
        meta_txt = str(spec.get("meta") or spec.get("author") or "Generated with Taskmaster")
        _add_textbox(
            slide, 10.28, 5.58, 2.15, 0.95, meta_txt,
            font_name=theme["font"], font_size=11.5, color_hex=theme["muted"], line_spacing=1.3,
        )

        kicker = str(spec.get("kicker") or "PRESENTATION").upper()
        _add_textbox(
            slide, 0.85, 1.55, 7.9, 0.34, kicker,
            font_name=theme["font"], font_size=12, color_hex=theme["accent"], bold=True,
        )
        title = str(spec.get("title") or deck_title)
        t_size = 44 if len(title) <= 34 else (36 if len(title) <= 58 else 30)
        _add_textbox(
            slide, 0.85, 2.02, 8.0, 2.2, title,
            font_name=theme["title_font"], font_size=t_size, color_hex=theme["text"], bold=True, line_spacing=1.12,
        )
        subtitle = str(spec.get("subtitle") or "")
        if subtitle:
            _add_textbox(
                slide, 0.85, 4.45, 7.8, 1.2, subtitle,
                font_name=theme["font"], font_size=17, color_hex=theme["muted"], line_spacing=1.35,
            )
        _add_rect(slide, 0.85, 6.25, 1.4, 0.07, theme["accent"])

    # ---------------- QUOTE ----------------
    elif layout == "quote":
        _add_rect(slide, 0.0, 0.0, 0.22, 7.5, theme["primary"])
        _add_textbox(
            slide, 1.0, 1.15, 1.2, 1.2, "“",
            font_name=theme["title_font"], font_size=96, color_hex=theme["accent"], bold=True,
        )
        quote = str(spec.get("quote") or spec.get("title") or "")
        q_size = 28 if len(quote) <= 120 else 23
        _add_textbox(
            slide, 1.35, 2.25, 10.6, 2.8, quote,
            font_name=theme["title_font"], font_size=q_size, color_hex=theme["text"], bold=False, line_spacing=1.32,
        )
        attr = str(spec.get("attribution") or spec.get("subtitle") or "")
        if attr:
            _add_rect(slide, 1.35, 5.25, 0.9, 0.05, theme["accent"])
            _add_textbox(
                slide, 1.35, 5.45, 10.0, 0.5, attr,
                font_name=theme["font"], font_size=14, color_hex=theme["muted"], bold=True,
            )
        _add_textbox(
            slide, 11.4, 7.05, 1.23, 0.28, f"{slide_num} / {total_slides}",
            font_name=theme["font"], font_size=9.5, color_hex=theme["muted"], align="right",
        )

    # ---------------- CLOSING / CTA ----------------
    elif layout in ("closing", "cta"):
        _add_rect(slide, 0.0, 0.0, 13.333, 0.10, theme["accent"])
        kicker = str(spec.get("kicker") or "SUMMARY & NEXT STEPS").upper()
        _add_textbox(
            slide, 0.85, 0.95, 11.6, 0.32, kicker,
            font_name=theme["font"], font_size=11.5, color_hex=theme["accent"], bold=True,
        )
        _add_textbox(
            slide, 0.85, 1.35, 11.6, 0.9, str(spec.get("title") or "Key Takeaways"),
            font_name=theme["title_font"], font_size=34, color_hex=theme["text"], bold=True,
        )
        takeaways = spec.get("bullets") or spec.get("takeaways") or []
        if takeaways:
            cols = min(3, max(1, len(takeaways)))
            gap = 0.35
            card_w = (11.63 - gap * (cols - 1)) / cols
            for i, item in enumerate(takeaways[:3]):
                cx = 0.85 + i * (card_w + gap)
                _add_rect(slide, cx, 2.6, card_w, 3.1, theme["surface"], border_hex=theme["border"], rounded=True)
                _add_rect(slide, cx, 2.6, card_w, 0.08, theme["primary"] if i % 2 == 0 else theme["accent"])
                _add_textbox(
                    slide, cx + 0.22, 2.85, 0.7, 0.45, f"0{i + 1}",
                    font_name=theme["font"], font_size=22, color_hex=theme["accent"], bold=True,
                )
                _add_textbox(
                    slide, cx + 0.22, 3.42, card_w - 0.44, 2.05, str(item),
                    font_name=theme["font"], font_size=14.5, color_hex=theme["text"], line_spacing=1.3,
                )
        sub = str(spec.get("subtitle") or "")
        if sub:
            _add_textbox(
                slide, 0.85, 6.1, 11.6, 0.55, sub,
                font_name=theme["font"], font_size=14, color_hex=theme["muted"],
            )
        _add_textbox(
            slide, 11.4, 7.05, 1.23, 0.28, f"{slide_num} / {total_slides}",
            font_name=theme["font"], font_size=9.5, color_hex=theme["muted"], align="right",
        )

    else:
        top_y = _add_slide_chrome(slide, spec, theme, deck_title, slide_num, total_slides)
        avail_h = 6.85 - top_y

        # ---------------- STATS / KPI ----------------
        if layout in ("stats", "kpi"):
            stats = spec.get("stats") or []
            n = min(4, max(1, len(stats)))
            gap = 0.30
            card_w = (11.93 - gap * (n - 1)) / n
            has_notes = bool(spec.get("bullets") or spec.get("body"))
            card_h = 2.75 if has_notes else min(3.8, avail_h - 0.3)
            for i, st in enumerate(stats[:4]):
                cx = 0.70 + i * (card_w + gap)
                _add_rect(slide, cx, top_y + 0.1, card_w, card_h, theme["surface"], border_hex=theme["border"], rounded=True)
                _add_rect(slide, cx, top_y + 0.1, card_w, 0.08, theme["primary"] if i % 2 == 0 else theme["accent"])
                val = str(st.get("value", "—"))
                vsize = 42 if len(val) <= 6 else (32 if len(val) <= 10 else 24)
                _add_textbox(
                    slide, cx + 0.2, top_y + 0.42, card_w - 0.4, 0.95, val,
                    font_name=theme["title_font"], font_size=vsize, color_hex=theme["accent"], bold=True,
                )
                _add_textbox(
                    slide, cx + 0.2, top_y + 1.42, card_w - 0.4, 0.42, str(st.get("label", "")),
                    font_name=theme["font"], font_size=13.5, color_hex=theme["text"], bold=True,
                )
                if st.get("detail"):
                    _add_textbox(
                        slide, cx + 0.2, top_y + 1.88, card_w - 0.4, card_h - 1.9, str(st.get("detail")),
                        font_name=theme["font"], font_size=11.5, color_hex=theme["muted"], line_spacing=1.25,
                    )
            if has_notes:
                ny = top_y + card_h + 0.35
                _add_rect(slide, 0.70, ny, 11.93, 6.82 - ny, theme["surface_alt"], border_hex=theme["border"], rounded=True)
                if spec.get("bullets"):
                    _add_bullet_list(slide, 0.92, ny + 0.16, 11.5, 6.65 - ny, spec["bullets"], theme, font_size=13.5, space_after=6)
                else:
                    _add_textbox(slide, 0.92, ny + 0.18, 11.5, 6.6 - ny, str(spec.get("body")), font_name=theme["font"], font_size=13.5, color_hex=theme["text"])

        # ---------------- CARDS / GRID ----------------
        elif layout in ("cards", "grid", "agenda", "section"):
            cards = spec.get("cards") or []
            if not cards and spec.get("bullets"):
                cards = [{"title": f"0{i+1}", "body": b} for i, b in enumerate(spec["bullets"][:4])]
            n = min(4, max(1, len(cards)))
            gap = 0.28
            card_w = (11.93 - gap * (n - 1)) / n
            card_h = min(4.65, avail_h - 0.15)
            for i, c in enumerate(cards[:4]):
                cx = 0.70 + i * (card_w + gap)
                _add_rect(slide, cx, top_y + 0.08, card_w, card_h, theme["surface"], border_hex=theme["border"], rounded=True)
                _add_rect(slide, cx, top_y + 0.08, card_w, 0.08, theme["primary"] if i % 2 == 0 else theme["accent"])
                cy = top_y + 0.30
                badge = str(c.get("badge") or c.get("tag") or f"0{i + 1}")
                _add_textbox(
                    slide, cx + 0.22, cy, card_w - 0.44, 0.30, badge.upper(),
                    font_name=theme["font"], font_size=10.5, color_hex=theme["accent"], bold=True,
                )
                cy += 0.34
                if c.get("title"):
                    _add_textbox(
                        slide, cx + 0.22, cy, card_w - 0.44, 0.52, str(c["title"]),
                        font_name=theme["title_font"], font_size=17 if n <= 3 else 15, color_hex=theme["text"], bold=True,
                    )
                    cy += 0.58
                if c.get("bullets"):
                    _add_bullet_list(
                        slide, cx + 0.20, cy, card_w - 0.40, (top_y + 0.08 + card_h) - cy - 0.15,
                        c["bullets"], theme, font_size=12.5 if n <= 3 else 11.5, space_after=6,
                    )
                elif c.get("body"):
                    _add_textbox(
                        slide, cx + 0.22, cy, card_w - 0.44, (top_y + 0.08 + card_h) - cy - 0.15,
                        str(c["body"]), font_name=theme["font"], font_size=13 if n <= 3 else 12,
                        color_hex=theme["muted"], line_spacing=1.32,
                    )

        # ---------------- TWO COLUMN / COMPARISON ----------------
        elif layout in ("two_column", "comparison"):
            left_obj = spec.get("left") or {
                "title": spec.get("left_title") or "Overview",
                "bullets": spec.get("left_bullets") or [],
                "body": spec.get("left_body") or "",
            }
            right_obj = spec.get("right") or {
                "title": spec.get("right_title") or "Key Actions",
                "bullets": spec.get("right_bullets") or [],
                "body": spec.get("right_body") or "",
            }
            col_w = 5.78
            col_h = min(4.75, avail_h - 0.15)
            for idx, (col, accent_c) in enumerate(((left_obj, theme["primary"]), (right_obj, theme["accent"]))):
                cx = 0.70 if idx == 0 else 6.85
                _add_rect(slide, cx, top_y + 0.08, col_w, col_h, theme["surface"], border_hex=theme["border"], rounded=True)
                _add_rect(slide, cx, top_y + 0.08, col_w, 0.08, accent_c)
                cy = top_y + 0.32
                if col.get("title"):
                    _add_textbox(
                        slide, cx + 0.26, cy, col_w - 0.52, 0.46, str(col["title"]),
                        font_name=theme["title_font"], font_size=18, color_hex=theme["text"], bold=True,
                    )
                    cy += 0.56
                if col.get("bullets"):
                    _add_bullet_list(
                        slide, cx + 0.24, cy, col_w - 0.48, (top_y + 0.08 + col_h) - cy - 0.16,
                        col["bullets"], theme, font_size=13.5, space_after=8,
                    )
                elif col.get("body"):
                    _add_textbox(
                        slide, cx + 0.26, cy, col_w - 0.52, (top_y + 0.08 + col_h) - cy - 0.16,
                        str(col["body"]), font_name=theme["font"], font_size=13.5, color_hex=theme["text"], line_spacing=1.35,
                    )

        # ---------------- CHART ----------------
        elif layout == "chart":
            chart_spec = spec.get("chart") or {}
            takeaways = spec.get("bullets") or spec.get("takeaways") or []
            if takeaways:
                png_buf = render_chart_png(chart_spec, theme, dark_mode=theme.get("dark", False), figsize=(6.8, 4.4))
                _add_rect(slide, 0.70, top_y + 0.08, 7.25, avail_h - 0.14, theme["surface"], border_hex=theme["border"], rounded=True)
                slide.shapes.add_picture(png_buf, Inches(0.85), Inches(top_y + 0.20), width=Inches(6.95))

                _add_rect(slide, 8.20, top_y + 0.08, 4.43, avail_h - 0.14, theme["surface_alt"], border_hex=theme["border"], rounded=True)
                _add_rect(slide, 8.20, top_y + 0.08, 4.43, 0.08, theme["accent"])
                _add_textbox(
                    slide, 8.42, top_y + 0.30, 4.0, 0.4, str(spec.get("takeaways_title") or "Key Insights"),
                    font_name=theme["title_font"], font_size=16, color_hex=theme["text"], bold=True,
                )
                _add_bullet_list(slide, 8.40, top_y + 0.80, 4.02, avail_h - 1.0, takeaways, theme, font_size=13, space_after=8)
            else:
                png_buf = render_chart_png(chart_spec, theme, dark_mode=theme.get("dark", False), figsize=(10.4, 4.5))
                _add_rect(slide, 0.70, top_y + 0.08, 11.93, avail_h - 0.14, theme["surface"], border_hex=theme["border"], rounded=True)
                slide.shapes.add_picture(png_buf, Inches(1.1), Inches(top_y + 0.20), width=Inches(11.1))

        # ---------------- TABLE ----------------
        elif layout == "table":
            tbl_spec = spec.get("table") or {}
            headers = [str(h) for h in (tbl_spec.get("headers") or [])]
            rows_data = tbl_spec.get("rows") or []
            if not headers and rows_data:
                headers = [f"Col {i + 1}" for i in range(len(rows_data[0]))]
            ncols = max(1, len(headers))
            nrows = 1 + len(rows_data)
            tbl_h = min(4.2, max(1.6, nrows * 0.56))
            shape = slide.shapes.add_table(nrows, ncols, Inches(0.70), Inches(top_y + 0.12), Inches(11.93), Inches(tbl_h))
            table = shape.table
            for c_idx, h in enumerate(headers):
                cell = table.cell(0, c_idx)
                cell.fill.solid()
                cell.fill.fore_color.rgb = _pptx_rgb(theme["primary"])
                p = cell.text_frame.paragraphs[0]
                p.text = h
                p.font.name = theme["font"]
                p.font.size = Pt(12.5)
                p.font.bold = True
                p.font.color.rgb = _pptx_rgb(theme["on_primary"])
            for r_idx, row in enumerate(rows_data):
                bg_c = theme["surface"] if r_idx % 2 == 0 else theme["surface_alt"]
                for c_idx in range(ncols):
                    val = str(row[c_idx]) if c_idx < len(row) else ""
                    cell = table.cell(r_idx + 1, c_idx)
                    cell.fill.solid()
                    cell.fill.fore_color.rgb = _pptx_rgb(bg_c)
                    p = cell.text_frame.paragraphs[0]
                    p.text = val
                    p.font.name = theme["font"]
                    p.font.size = Pt(11.5)
                    p.font.bold = c_idx == 0
                    p.font.color.rgb = _pptx_rgb(theme["text"])
            if spec.get("body") or spec.get("callout"):
                note = str(spec.get("callout") or spec.get("body"))
                ny = top_y + 0.25 + tbl_h
                if ny < 6.4:
                    _add_rect(slide, 0.70, ny, 11.93, 6.75 - ny, theme["surface"], border_hex=theme["border"], rounded=True)
                    _add_textbox(slide, 0.92, ny + 0.14, 11.5, 6.5 - ny, note, font_name=theme["font"], font_size=12.5, color_hex=theme["muted"])

        # ---------------- TIMELINE / PROCESS ----------------
        elif layout in ("timeline", "process"):
            steps = spec.get("timeline") or spec.get("steps") or []
            n = min(5, max(1, len(steps)))
            gap = 0.24
            card_w = (11.93 - gap * (n - 1)) / n
            line_y = top_y + 0.65
            _add_rect(slide, 0.90, line_y, 11.53, 0.04, theme["border"])
            for i, st in enumerate(steps[:5]):
                cx = 0.70 + i * (card_w + gap)
                node_x = cx + card_w / 2 - 0.24
                _add_oval(slide, node_x, line_y - 0.22, 0.48, theme["primary"] if i % 2 == 0 else theme["accent"])
                _add_textbox(
                    slide, node_x, line_y - 0.22, 0.48, 0.48, str(i + 1),
                    font_name=theme["font"], font_size=14, color_hex=theme["on_primary"], bold=True, align="center", valign="middle",
                )
                card_y = line_y + 0.48
                card_h = 6.78 - card_y
                _add_rect(slide, cx, card_y, card_w, card_h, theme["surface"], border_hex=theme["border"], rounded=True)
                label = str(st.get("phase") or st.get("time") or f"Step {i + 1}")
                _add_textbox(
                    slide, cx + 0.16, card_y + 0.16, card_w - 0.32, 0.28, label.upper(),
                    font_name=theme["font"], font_size=10, color_hex=theme["accent"], bold=True,
                )
                _add_textbox(
                    slide, cx + 0.16, card_y + 0.46, card_w - 0.32, 0.55, str(st.get("title") or ""),
                    font_name=theme["title_font"], font_size=14.5, color_hex=theme["text"], bold=True,
                )
                _add_textbox(
                    slide, cx + 0.16, card_y + 1.06, card_w - 0.32, card_h - 1.2, str(st.get("detail") or st.get("body") or ""),
                    font_name=theme["font"], font_size=11.5, color_hex=theme["muted"], line_spacing=1.28,
                )

        # ---------------- BULLETS / CONTENT (Asymmetric Split) ----------------
        else:
            callout = str(spec.get("callout") or spec.get("highlight") or "").strip()
            bullets = spec.get("bullets") or []
            body = str(spec.get("body") or "").strip()
            if callout:
                _add_rect(slide, 0.70, top_y + 0.10, 3.85, avail_h - 0.18, theme["surface"], border_hex=theme["border"], rounded=True)
                _add_rect(slide, 0.70, top_y + 0.10, 0.10, avail_h - 0.18, theme["accent"])
                _add_textbox(
                    slide, 1.00, top_y + 0.34, 3.32, 0.32, "KEY TAKEAWAY",
                    font_name=theme["font"], font_size=10.5, color_hex=theme["accent"], bold=True,
                )
                _add_textbox(
                    slide, 1.00, top_y + 0.74, 3.32, avail_h - 1.0, callout,
                    font_name=theme["title_font"], font_size=18, color_hex=theme["text"], bold=True, line_spacing=1.32,
                )
                if bullets:
                    _add_bullet_list(slide, 4.92, top_y + 0.14, 7.70, avail_h - 0.22, bullets, theme, font_size=14.5, space_after=11)
                elif body:
                    _add_textbox(slide, 4.92, top_y + 0.14, 7.70, avail_h - 0.22, body, font_name=theme["font"], font_size=14.5, color_hex=theme["text"], line_spacing=1.38)
            else:
                _add_rect(slide, 0.70, top_y + 0.10, 11.93, avail_h - 0.18, theme["surface"], border_hex=theme["border"], rounded=True)
                if bullets:
                    _add_bullet_list(slide, 1.00, top_y + 0.30, 11.33, avail_h - 0.55, bullets, theme, font_size=15.5, space_after=12)
                elif body:
                    _add_textbox(slide, 1.00, top_y + 0.30, 11.33, avail_h - 0.55, body, font_name=theme["font"], font_size=15, color_hex=theme["text"], line_spacing=1.38)

    notes = str(spec.get("notes") or "").strip()
    if notes:
        try:
            slide.notes_slide.notes_text_frame.text = notes
        except Exception:
            pass
    return slide


def cmd_create_pptx(args):
    from pptx import Presentation
    from pptx.util import Inches

    out_path = Path(args["output_path"])
    out_path.parent.mkdir(parents=True, exist_ok=True)
    title = str(args.get("title") or "Presentation").strip()
    theme = resolve_pptx_theme(args.get("theme") or "midnight")
    slides_spec = args.get("slides") or []
    if not slides_spec:
        raise ValueError("`slides` must be a non-empty array of slide objects")

    prs = Presentation()
    prs.slide_width = Inches(13.333)
    prs.slide_height = Inches(7.5)

    total = len(slides_spec)
    for idx, s_spec in enumerate(slides_spec, start=1):
        # Enforce strict deck-wide theme coherence: every slide carries the exact same theme colors.
        render_styled_slide(prs, s_spec, theme, title, idx, total)

    prs.save(str(out_path))
    return {
        "ok": True,
        "output_path": str(out_path),
        "title": title,
        "slide_count": len(prs.slides),
        "theme": args.get("theme") or "midnight",
    }


# ---------------------------------------------------------------------------
# DOCX Creation Engine
# ---------------------------------------------------------------------------

def _set_cell_shading(cell, hex_color):
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn

    tcPr = cell._tc.get_or_add_tcPr()
    shd = OxmlElement("w:shd")
    shd.set(qn("w:val"), "clear")
    shd.set(qn("w:color"), "auto")
    shd.set(qn("w:fill"), clean_hex(hex_color).lstrip("#"))
    tcPr.append(shd)


def _set_cell_margins(cell, top=110, bottom=110, left=150, right=150):
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn

    tcPr = cell._tc.get_or_add_tcPr()
    tcMar = OxmlElement("w:tcMar")
    for side, val in (("top", top), ("bottom", bottom), ("left", left), ("right", right)):
        node = OxmlElement(f"w:{side}")
        node.set(qn("w:w"), str(val))
        node.set(qn("w:type"), "dxa")
        tcMar.append(node)
    tcPr.append(tcMar)


def _set_table_borders(table, border_hex):
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn

    tblPr = table._tbl.tblPr
    borders = OxmlElement("w:tblBorders")
    col = clean_hex(border_hex).lstrip("#")
    for side in ("top", "left", "bottom", "right", "insideH", "insideV"):
        el = OxmlElement(f"w:{side}")
        el.set(qn("w:val"), "single")
        el.set(qn("w:sz"), "4")
        el.set(qn("w:space"), "0")
        el.set(qn("w:color"), col)
        borders.append(el)
    tblPr.append(borders)


def _docx_rgb(hex_color):
    from docx.shared import RGBColor
    r, g, b = hex_to_rgb_tuple(hex_color)
    return RGBColor(r, g, b)


def _write_docx_rich(p, text, font_name, font_size_pt, color_hex, bold_default=False):
    from docx.shared import Pt

    parts = re.split(r"(\*\*[^*]+\*\*|\*[^*]+\*)", str(text))
    for part in parts:
        if not part:
            continue
        is_bold = bold_default
        is_italic = False
        content = part
        if part.startswith("**") and part.endswith("**") and len(part) > 4:
            content = part[2:-2]
            is_bold = True
        elif part.startswith("*") and part.endswith("*") and len(part) > 2:
            content = part[1:-1]
            is_italic = True
        run = p.add_run(content)
        run.font.name = font_name
        run.font.size = Pt(font_size_pt)
        run.bold = is_bold
        run.italic = is_italic
        run.font.color.rgb = _docx_rgb(color_hex)


def _add_page_number_field(run):
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn

    fldChar1 = OxmlElement("w:fldChar")
    fldChar1.set(qn("w:fldCharType"), "begin")
    instrText = OxmlElement("w:instrText")
    instrText.set(qn("xml:space"), "preserve")
    instrText.text = "PAGE"
    fldChar2 = OxmlElement("w:fldChar")
    fldChar2.set(qn("w:fldCharType"), "separate")
    fldChar3 = OxmlElement("w:fldChar")
    fldChar3.set(qn("w:fldCharType"), "end")
    run._r.append(fldChar1)
    run._r.append(instrText)
    run._r.append(fldChar2)
    run._r.append(fldChar3)


def _append_docx_blocks(doc, blocks, theme):
    from docx.enum.table import WD_TABLE_ALIGNMENT
    from docx.enum.text import WD_ALIGN_PARAGRAPH
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn
    from docx.shared import Inches, Pt

    font = theme["font"]
    for block in blocks:
        if isinstance(block, str):
            p = doc.add_paragraph()
            p.paragraph_format.space_after = Pt(7)
            p.paragraph_format.line_spacing = 1.25
            _write_docx_rich(p, block, font, 10.5, theme["text"])
            continue
        btype = str(block.get("type") or "paragraph").lower().strip()
        if btype == "heading":
            lvl = int(block.get("level") or 1)
            lvl = max(1, min(3, lvl))
            p = doc.add_paragraph()
            p.paragraph_format.space_before = Pt(16 if lvl == 1 else 12)
            p.paragraph_format.space_after = Pt(5)
            p.paragraph_format.keep_with_next = True
            sizes = {1: 16.5, 2: 13.5, 3: 11.5}
            col = theme["primary"] if lvl <= 2 else theme["accent"]
            _write_docx_rich(p, str(block.get("text") or ""), font, sizes[lvl], col, bold_default=True)
            if lvl == 1:
                pPr = p._p.get_or_add_pPr()
                pBdr = OxmlElement("w:pBdr")
                bottom = OxmlElement("w:bottom")
                bottom.set(qn("w:val"), "single")
                bottom.set(qn("w:sz"), "6")
                bottom.set(qn("w:space"), "4")
                bottom.set(qn("w:color"), clean_hex(theme["border"]).lstrip("#"))
                pBdr.append(bottom)
                pPr.append(pBdr)
        elif btype == "paragraph":
            p = doc.add_paragraph()
            p.paragraph_format.space_after = Pt(7)
            p.paragraph_format.line_spacing = 1.28
            _write_docx_rich(p, str(block.get("text") or ""), font, 10.5, theme["text"])
        elif btype in ("bullets", "numbered"):
            items = block.get("items") or []
            for idx, item in enumerate(items, start=1):
                p = doc.add_paragraph()
                p.paragraph_format.left_indent = Inches(0.28)
                p.paragraph_format.first_line_indent = Inches(-0.18)
                p.paragraph_format.space_after = Pt(4)
                p.paragraph_format.line_spacing = 1.22
                marker = f"{idx}. " if btype == "numbered" else "•  "
                mr = p.add_run(marker)
                mr.font.name = font
                mr.font.size = Pt(10.5)
                mr.bold = True
                mr.font.color.rgb = _docx_rgb(theme["accent"])
                _write_docx_rich(p, str(item), font, 10.5, theme["text"])
        elif btype == "callout":
            tbl = doc.add_table(rows=1, cols=1)
            tbl.alignment = WD_TABLE_ALIGNMENT.CENTER
            cell = tbl.cell(0, 0)
            _set_cell_shading(cell, theme["surface"])
            _set_cell_margins(cell, top=140, bottom=140, left=200, right=180)
            tcPr = cell._tc.get_or_add_tcPr()
            borders = OxmlElement("w:tcBorders")
            left_b = OxmlElement("w:left")
            left_b.set(qn("w:val"), "single")
            left_b.set(qn("w:sz"), "24")
            left_b.set(qn("w:color"), clean_hex(theme["accent"]).lstrip("#"))
            borders.append(left_b)
            for s in ("top", "right", "bottom"):
                b_el = OxmlElement(f"w:{s}")
                b_el.set(qn("w:val"), "none")
                borders.append(b_el)
            tcPr.append(borders)
            p0 = cell.paragraphs[0]
            p0.paragraph_format.space_after = Pt(3)
            if block.get("title"):
                _write_docx_rich(p0, str(block["title"]), font, 10.5, theme["primary"], bold_default=True)
                p1 = cell.add_paragraph()
                p1.paragraph_format.space_after = Pt(0)
                p1.paragraph_format.line_spacing = 1.24
                _write_docx_rich(p1, str(block.get("text") or ""), font, 10, theme["text"])
            else:
                _write_docx_rich(p0, str(block.get("text") or ""), font, 10, theme["text"])
            spacer = doc.add_paragraph()
            spacer.paragraph_format.space_after = Pt(4)
        elif btype == "stats":
            stats = block.get("items") or block.get("stats") or []
            if stats:
                tbl = doc.add_table(rows=1, cols=min(4, len(stats)))
                tbl.alignment = WD_TABLE_ALIGNMENT.CENTER
                _set_table_borders(tbl, theme["border"])
                for i, st in enumerate(stats[:4]):
                    cell = tbl.cell(0, i)
                    _set_cell_shading(cell, theme["surface"])
                    _set_cell_margins(cell, top=130, bottom=130, left=130, right=130)
                    p = cell.paragraphs[0]
                    p.alignment = WD_ALIGN_PARAGRAPH.CENTER
                    p.paragraph_format.space_after = Pt(2)
                    _write_docx_rich(p, str(st.get("value", "—")), font, 18, theme["accent"], bold_default=True)
                    p2 = cell.add_paragraph()
                    p2.alignment = WD_ALIGN_PARAGRAPH.CENTER
                    p2.paragraph_format.space_after = Pt(0)
                    _write_docx_rich(p2, str(st.get("label", "")), font, 9, theme["muted"], bold_default=True)
                spacer = doc.add_paragraph()
                spacer.paragraph_format.space_after = Pt(6)
        elif btype == "table":
            headers = [str(h) for h in (block.get("headers") or [])]
            rows = block.get("rows") or []
            ncols = max(len(headers), max((len(r) for r in rows), default=0))
            if ncols > 0:
                tbl = doc.add_table(rows=(1 if headers else 0) + len(rows), cols=ncols)
                tbl.alignment = WD_TABLE_ALIGNMENT.CENTER
                _set_table_borders(tbl, theme["border"])
                row_offset = 0
                if headers:
                    row_offset = 1
                    for c_idx in range(ncols):
                        cell = tbl.cell(0, c_idx)
                        _set_cell_shading(cell, theme["primary"])
                        _set_cell_margins(cell, top=100, bottom=100, left=130, right=130)
                        p = cell.paragraphs[0]
                        p.paragraph_format.space_after = Pt(0)
                        _write_docx_rich(
                            p, headers[c_idx] if c_idx < len(headers) else "", font, 9.5, "#FFFFFF", bold_default=True
                        )
                for r_idx, row in enumerate(rows):
                    for c_idx in range(ncols):
                        cell = tbl.cell(r_idx + row_offset, c_idx)
                        if r_idx % 2 == 1:
                            _set_cell_shading(cell, theme["surface"])
                        _set_cell_margins(cell, top=85, bottom=85, left=130, right=130)
                        p = cell.paragraphs[0]
                        p.paragraph_format.space_after = Pt(0)
                        val = str(row[c_idx]) if c_idx < len(row) else ""
                        _write_docx_rich(p, val, font, 9.5, theme["text"], bold_default=(c_idx == 0))
                spacer = doc.add_paragraph()
                spacer.paragraph_format.space_after = Pt(6)
        elif btype == "chart":
            chart_spec = block.get("chart") or block
            png_buf = render_chart_png(chart_spec, theme, dark_mode=False, figsize=(6.5, 3.6))
            p = doc.add_paragraph()
            p.alignment = WD_ALIGN_PARAGRAPH.CENTER
            p.paragraph_format.space_before = Pt(4)
            p.paragraph_format.space_after = Pt(8)
            p.add_run().add_picture(png_buf, width=Inches(6.2))
        elif btype == "page_break":
            doc.add_page_break()


def cmd_create_docx(args):
    from docx import Document
    from docx.enum.text import WD_ALIGN_PARAGRAPH
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn
    from docx.shared import Inches, Pt

    out_path = Path(args["output_path"])
    out_path.parent.mkdir(parents=True, exist_ok=True)
    title = str(args.get("title") or "Document").strip()
    subtitle = str(args.get("subtitle") or "").strip()
    kicker = str(args.get("kicker") or "").strip().upper()
    meta = str(args.get("meta") or args.get("author") or "").strip()
    theme = resolve_docx_theme(args.get("theme") or "executive")

    doc = Document()
    for sec in doc.sections:
        sec.top_margin = Inches(0.85)
        sec.bottom_margin = Inches(0.85)
        sec.left_margin = Inches(0.90)
        sec.right_margin = Inches(0.90)
        sec.different_first_page_header_footer = True
        # Running header on pages 2+
        hp = sec.header.paragraphs[0]
        hp.alignment = WD_ALIGN_PARAGRAPH.RIGHT
        hr = hp.add_run(title)
        hr.font.name = theme["font"]
        hr.font.size = Pt(8.5)
        hr.font.color.rgb = _docx_rgb(theme["muted"])
        # Running footer with page number
        fp = sec.footer.paragraphs[0]
        fp.alignment = WD_ALIGN_PARAGRAPH.RIGHT
        fr1 = fp.add_run("Page ")
        fr1.font.name = theme["font"]
        fr1.font.size = Pt(8.5)
        fr1.font.color.rgb = _docx_rgb(theme["muted"])
        fr2 = fp.add_run()
        fr2.font.name = theme["font"]
        fr2.font.size = Pt(8.5)
        fr2.font.color.rgb = _docx_rgb(theme["muted"])
        _add_page_number_field(fr2)

    # Title Header Block
    if kicker:
        kp = doc.add_paragraph()
        kp.paragraph_format.space_after = Pt(2)
        _write_docx_rich(kp, kicker, theme["font"], 9.5, theme["accent"], bold_default=True)

    tp = doc.add_paragraph()
    tp.paragraph_format.space_after = Pt(4)
    _write_docx_rich(tp, title, theme["font"], 24, theme["primary"], bold_default=True)

    if subtitle:
        sp = doc.add_paragraph()
        sp.paragraph_format.space_after = Pt(6)
        _write_docx_rich(sp, subtitle, theme["font"], 12.5, theme["muted"])

    if meta:
        mp = doc.add_paragraph()
        mp.paragraph_format.space_after = Pt(12)
        _write_docx_rich(mp, meta, theme["font"], 9.5, theme["muted"])
        rule_p = mp
    else:
        rule_p = sp if subtitle else tp

    # Accent bottom rule under document header
    pPr = rule_p._p.get_or_add_pPr()
    pBdr = OxmlElement("w:pBdr")
    bottom = OxmlElement("w:bottom")
    bottom.set(qn("w:val"), "single")
    bottom.set(qn("w:sz"), "18")
    bottom.set(qn("w:space"), "6")
    bottom.set(qn("w:color"), clean_hex(theme["accent"]).lstrip("#"))
    pBdr.append(bottom)
    pPr.append(pBdr)

    blocks = []
    if args.get("blocks"):
        blocks = args["blocks"]
    elif args.get("sections"):
        for sec in args["sections"]:
            if sec.get("heading"):
                blocks.append({"type": "heading", "level": sec.get("level", 1), "text": sec["heading"]})
            if sec.get("body"):
                blocks.append({"type": "paragraph", "text": sec["body"]})
            if sec.get("paragraphs"):
                for para in sec["paragraphs"]:
                    blocks.append({"type": "paragraph", "text": para})
            if sec.get("bullets"):
                blocks.append({"type": "bullets", "items": sec["bullets"]})
            if sec.get("numbered"):
                blocks.append({"type": "numbered", "items": sec["numbered"]})
            if sec.get("callout"):
                c = sec["callout"]
                if isinstance(c, str):
                    blocks.append({"type": "callout", "text": c})
                else:
                    blocks.append({"type": "callout", **c})
            if sec.get("stats"):
                blocks.append({"type": "stats", "items": sec["stats"]})
            if sec.get("table"):
                blocks.append({"type": "table", **sec["table"]})
            if sec.get("chart"):
                blocks.append({"type": "chart", "chart": sec["chart"]})
            if sec.get("blocks"):
                blocks.extend(sec["blocks"])

    _append_docx_blocks(doc, blocks, theme)
    doc.save(str(out_path))
    return {
        "ok": True,
        "output_path": str(out_path),
        "title": title,
        "paragraph_count": len(doc.paragraphs),
        "table_count": len(doc.tables),
    }


# ---------------------------------------------------------------------------
# Document Inspection Engine (.pptx, .docx, .pdf, .xlsx, .md, .txt)
# ---------------------------------------------------------------------------

def _extract_pptx_theme_colors(prs):
    """Best-effort extraction of theme colors from an existing PPTX master."""
    colors = {}
    try:
        master = prs.slide_masters[0]
        for rel in master.part.rels.values():
            if "theme" in str(rel.reltype):
                from lxml import etree
                root = etree.fromstring(rel.target_part.blob)
                ns = {"a": "http://schemas.openxmlformats.org/drawingml/2006/main"}
                clr = root.find(".//a:clrScheme", ns)
                if clr is not None:
                    for tag in ("dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3"):
                        node = clr.find(f"a:{tag}", ns)
                        if node is not None:
                            srgb = node.find("a:srgbClr", ns)
                            sysclr = node.find("a:sysClr", ns)
                            if srgb is not None and srgb.get("val"):
                                colors[tag] = "#" + srgb.get("val")
                            elif sysclr is not None and sysclr.get("lastClr"):
                                colors[tag] = "#" + sysclr.get("lastClr")
    except Exception:
        pass
    return colors


def cmd_inspect(args):
    path = Path(args["path"])
    if not path.is_file():
        raise FileNotFoundError(f"File not found: {path}")
    ext = path.suffix.lower()

    if ext == ".pptx":
        from pptx import Presentation

        prs = Presentation(str(path))
        layouts = [{"index": i, "name": lay.name} for i, lay in enumerate(prs.slide_layouts)]
        slides = []
        for s_idx, slide in enumerate(prs.slides):
            shapes = []
            for sh_idx, sh in enumerate(slide.shapes):
                item = {
                    "shape_idx": sh_idx,
                    "name": sh.name,
                    "type": str(sh.shape_type).split("(")[0].strip(),
                }
                if sh.has_text_frame:
                    txt = sh.text_frame.text.strip()
                    if txt:
                        item["text"] = txt[:500]
                if sh.has_table:
                    rows = []
                    for r in sh.table.rows:
                        rows.append([c.text.strip()[:120] for c in r.cells])
                    item["table"] = rows[:20]
                shapes.append(item)
            notes = ""
            try:
                if slide.has_notes_slide:
                    notes = slide.notes_slide.notes_text_frame.text.strip()[:300]
            except Exception:
                pass
            slides.append({
                "slide_index": s_idx,
                "layout": slide.slide_layout.name if slide.slide_layout else "",
                "shapes": shapes,
                "notes": notes,
            })
        return {
            "ok": True,
            "kind": "pptx",
            "filename": path.name,
            "slide_count": len(prs.slides),
            "width_in": round(prs.slide_width.inches, 2),
            "height_in": round(prs.slide_height.inches, 2),
            "theme_colors": _extract_pptx_theme_colors(prs),
            "layouts": layouts,
            "slides": slides,
        }

    if ext == ".docx":
        from docx import Document

        doc = Document(str(path))
        paras = []
        for i, p in enumerate(doc.paragraphs):
            txt = p.text.strip()
            if txt:
                paras.append({
                    "index": i,
                    "style": p.style.name if p.style else "Normal",
                    "text": txt[:500],
                })
        tables = []
        for t_idx, t in enumerate(doc.tables):
            rows = [[c.text.strip()[:120] for c in r.cells] for r in t.rows]
            tables.append({"table_index": t_idx, "rows": rows[:30]})
        headers = [s.header.paragraphs[0].text.strip() for s in doc.sections if s.header.paragraphs and s.header.paragraphs[0].text.strip()]
        styles = [s.name for s in doc.styles if getattr(s, "name", None)][:40]
        return {
            "ok": True,
            "kind": "docx",
            "filename": path.name,
            "paragraph_count": len(doc.paragraphs),
            "non_empty_paragraphs": paras[:120],
            "tables": tables[:20],
            "headers": headers,
            "styles": styles,
        }

    if ext == ".pdf":
        from pypdf import PdfReader

        reader = PdfReader(str(path))
        pages = []
        for i, pg in enumerate(reader.pages[:40]):
            pages.append({"page": i + 1, "text": (pg.extract_text() or "").strip()[:1200]})
        return {
            "ok": True,
            "kind": "pdf",
            "filename": path.name,
            "page_count": len(reader.pages),
            "pages": pages,
        }

    if ext == ".xlsx":
        import openpyxl

        wb = openpyxl.load_workbook(str(path), data_only=True)
        sheets = []
        for name in wb.sheetnames[:10]:
            ws = wb[name]
            preview = []
            for row in ws.iter_rows(max_row=25, max_col=12, values_only=True):
                if any(v is not None for v in row):
                    preview.append(["" if v is None else str(v)[:80] for v in row])
            sheets.append({"name": name, "rows": ws.max_row, "cols": ws.max_column, "preview": preview})
        return {"ok": True, "kind": "xlsx", "filename": path.name, "sheets": sheets}

    # Plain text / Markdown / CSV
    text = path.read_text(encoding="utf-8", errors="replace")
    return {
        "ok": True,
        "kind": ext.lstrip(".") or "text",
        "filename": path.name,
        "chars": len(text),
        "preview": text[:6000],
    }


# ---------------------------------------------------------------------------
# Template- & Format-Preserving PPTX Editor
# ---------------------------------------------------------------------------

def _replace_in_text_frame(tf, find_text, replace_text):
    hits = 0
    for p in tf.paragraphs:
        full = "".join(r.text for r in p.runs)
        if find_text not in full:
            continue
        # Try single-run replacement first so per-run bold/color stays untouched.
        replaced_in_run = False
        for r in p.runs:
            if find_text in r.text:
                r.text = r.text.replace(find_text, replace_text)
                replaced_in_run = True
                hits += 1
        if not replaced_in_run and p.runs:
            # Match spanned multiple runs: preserve first run's style.
            p.runs[0].text = full.replace(find_text, replace_text)
            for r in p.runs[1:]:
                r.text = ""
            hits += 1
    return hits


def _set_text_preserving_style(tf, new_text):
    lines = str(new_text).split("\n")
    if not tf.paragraphs:
        tf.text = str(new_text)
        return
    # Capture template font properties from first existing run
    tmpl_font = None
    for p in tf.paragraphs:
        if p.runs:
            r0 = p.runs[0]
            tmpl_font = (r0.font.name, r0.font.size, r0.font.bold, r0.font.italic, r0.font.color)
            break
    # Clear existing paragraphs except first
    while len(tf.paragraphs) > 1:
        p_el = tf.paragraphs[-1]._p
        p_el.getparent().remove(p_el)
    for idx, line in enumerate(lines):
        p = tf.paragraphs[0] if idx == 0 else tf.add_paragraph()
        if idx == 0 and p.runs:
            p.runs[0].text = line
            for r in p.runs[1:]:
                r.text = ""
        else:
            r = p.add_run()
            r.text = line
            if tmpl_font:
                name, size, bold, italic, color = tmpl_font
                if name:
                    r.font.name = name
                if size:
                    r.font.size = size
                if bold is not None:
                    r.font.bold = bold
                if italic is not None:
                    r.font.italic = italic
                try:
                    if color and color.type is not None and color.rgb is not None:
                        r.font.color.rgb = color.rgb
                except Exception:
                    pass


def _duplicate_slide(prs, src_idx):
    src = prs.slides[src_idx]
    dest = prs.slides.add_slide(src.slide_layout)
    # Remove default empty placeholders from dest so cloned shapes don't overlap them
    for sh in list(dest.shapes):
        sp = sh._element
        sp.getparent().remove(sp)
    for sh in src.shapes:
        dest.shapes._spTree.insert_element_before(copy.deepcopy(sh._element), "p:extLst")
    return dest


def _delete_slide(prs, idx):
    rId = prs.slides._sldIdLst[idx].rId
    prs.part.drop_rel(rId)
    del prs.slides._sldIdLst[idx]


def cmd_edit_pptx(args):
    from pptx import Presentation

    src_path = Path(args["source_path"])
    if not src_path.is_file():
        raise FileNotFoundError(f"Source PPTX not found: {src_path}")
    out_path = Path(args["output_path"])
    out_path.parent.mkdir(parents=True, exist_ok=True)
    ops = args.get("operations") or []
    if not ops:
        raise ValueError("`operations` must be a non-empty array")

    prs = Presentation(str(src_path))
    extracted = _extract_pptx_theme_colors(prs)
    matched_theme = resolve_pptx_theme({
        "name": "minimal",
        "bg": extracted.get("lt1", "#FFFFFF"),
        "surface": extracted.get("lt2", "#F4F4F5"),
        "primary": extracted.get("accent1", "#18181B"),
        "accent": extracted.get("accent2", extracted.get("accent1", "#2563EB")),
        "text": extracted.get("dk1", "#09090B"),
        "muted": extracted.get("dk2", "#71717A"),
    })

    log = []
    for op in ops:
        kind = str(op.get("op") or "").lower().strip()
        if kind == "replace_text":
            find_s = str(op.get("find") or "")
            rep_s = str(op.get("replace") or "")
            target_slide = op.get("slide_index")
            hits = 0
            for s_idx, slide in enumerate(prs.slides):
                if target_slide is not None and s_idx != int(target_slide):
                    continue
                for sh in slide.shapes:
                    if sh.has_text_frame:
                        hits += _replace_in_text_frame(sh.text_frame, find_s, rep_s)
                    if sh.has_table:
                        for r in sh.table.rows:
                            for c in r.cells:
                                hits += _replace_in_text_frame(c.text_frame, find_s, rep_s)
            log.append(f"replace_text `{find_s}` -> `{rep_s}` ({hits} hits)")
        elif kind == "set_shape_text":
            s_idx = int(op["slide_index"])
            slide = prs.slides[s_idx]
            target = None
            if op.get("shape_idx") is not None:
                target = slide.shapes[int(op["shape_idx"])]
            elif op.get("shape_name"):
                nm = str(op["shape_name"]).lower()
                for sh in slide.shapes:
                    if sh.name.lower() == nm:
                        target = sh
                        break
            if target is None or not target.has_text_frame:
                raise ValueError(f"Shape not found or has no text frame on slide {s_idx}")
            _set_text_preserving_style(target.text_frame, str(op.get("text") or ""))
            log.append(f"set_shape_text slide {s_idx} `{target.name}`")
        elif kind == "update_table_cell":
            s_idx = int(op["slide_index"])
            slide = prs.slides[s_idx]
            sh_idx = int(op["shape_idx"])
            tbl = slide.shapes[sh_idx].table
            cell = tbl.cell(int(op["row"]), int(op["col"]))
            _set_text_preserving_style(cell.text_frame, str(op.get("text") or ""))
            log.append(f"update_table_cell slide {s_idx} ({op['row']},{op['col']})")
        elif kind == "duplicate_slide":
            src_idx = int(op["slide_index"])
            new_slide = _duplicate_slide(prs, src_idx)
            replacements = op.get("replacements") or {}
            for k, v in replacements.items():
                for sh in new_slide.shapes:
                    if sh.has_text_frame:
                        _replace_in_text_frame(sh.text_frame, str(k), str(v))
            log.append(f"duplicate_slide {src_idx} -> slide {len(prs.slides) - 1}")
        elif kind == "add_slide_from_layout":
            lay_idx = int(op.get("layout_index", 1))
            lay = prs.slide_layouts[min(lay_idx, len(prs.slide_layouts) - 1)]
            sl = prs.slides.add_slide(lay)
            if op.get("title") and sl.shapes.title:
                _set_text_preserving_style(sl.shapes.title.text_frame, str(op["title"]))
            body_text = op.get("body")
            if op.get("bullets"):
                body_text = "\n".join(str(b) for b in op["bullets"])
            if body_text:
                for ph in sl.placeholders:
                    if ph.placeholder_format.idx != 0 and ph.has_text_frame:
                        _set_text_preserving_style(ph.text_frame, str(body_text))
                        break
            log.append(f"add_slide_from_layout {lay.name}")
        elif kind == "add_styled_slide":
            slide_spec = op.get("slide") or op
            render_styled_slide(
                prs,
                slide_spec,
                matched_theme,
                str(args.get("title") or src_path.stem),
                len(prs.slides) + 1,
                len(prs.slides) + 1,
            )
            log.append(f"add_styled_slide `{slide_spec.get('title', 'slide')}`")
        elif kind == "delete_slide":
            idx = int(op["slide_index"])
            _delete_slide(prs, idx)
            log.append(f"delete_slide {idx}")
        elif kind == "set_notes":
            s_idx = int(op["slide_index"])
            prs.slides[s_idx].notes_slide.notes_text_frame.text = str(op.get("notes") or "")
            log.append(f"set_notes slide {s_idx}")
        else:
            raise ValueError(f"Unknown edit_pptx operation `{kind}`")

    prs.save(str(out_path))
    return {
        "ok": True,
        "output_path": str(out_path),
        "slide_count": len(prs.slides),
        "applied": log,
    }


# ---------------------------------------------------------------------------
# Style- & Format-Preserving DOCX Editor
# ---------------------------------------------------------------------------

def _replace_in_docx_paragraph(p, find_s, rep_s):
    full = "".join(r.text for r in p.runs)
    if find_s not in full:
        return 0
    hits = 0
    for r in p.runs:
        if find_s in r.text:
            r.text = r.text.replace(find_s, rep_s)
            hits += 1
    if hits == 0 and p.runs:
        p.runs[0].text = full.replace(find_s, rep_s)
        for r in p.runs[1:]:
            r.text = ""
        hits = 1
    return hits


def _set_docx_para_preserving_style(p, new_text):
    if p.runs:
        p.runs[0].text = str(new_text)
        for r in p.runs[1:]:
            r.text = ""
    else:
        p.text = str(new_text)


def cmd_edit_docx(args):
    from docx import Document

    src_path = Path(args["source_path"])
    if not src_path.is_file():
        raise FileNotFoundError(f"Source DOCX not found: {src_path}")
    out_path = Path(args["output_path"])
    out_path.parent.mkdir(parents=True, exist_ok=True)
    ops = args.get("operations") or []
    if not ops:
        raise ValueError("`operations` must be a non-empty array")

    doc = Document(str(src_path))
    theme = resolve_docx_theme(args.get("theme") or "executive")
    log = []

    for op in ops:
        kind = str(op.get("op") or "").lower().strip()
        if kind == "replace_text":
            find_s = str(op.get("find") or "")
            rep_s = str(op.get("replace") or "")
            hits = 0
            for p in doc.paragraphs:
                hits += _replace_in_docx_paragraph(p, find_s, rep_s)
            for t in doc.tables:
                for r in t.rows:
                    for c in r.cells:
                        for p in c.paragraphs:
                            hits += _replace_in_docx_paragraph(p, find_s, rep_s)
            for sec in doc.sections:
                for p in sec.header.paragraphs:
                    hits += _replace_in_docx_paragraph(p, find_s, rep_s)
                for p in sec.footer.paragraphs:
                    hits += _replace_in_docx_paragraph(p, find_s, rep_s)
            log.append(f"replace_text `{find_s}` -> `{rep_s}` ({hits} hits)")
        elif kind == "update_paragraph":
            idx = int(op["index"])
            _set_docx_para_preserving_style(doc.paragraphs[idx], str(op.get("text") or ""))
            log.append(f"update_paragraph #{idx}")
        elif kind == "insert_paragraph":
            text = str(op.get("text") or "")
            style = op.get("style")
            if op.get("before_index") is not None:
                ref = doc.paragraphs[int(op["before_index"])]
                p = ref.insert_paragraph_before(text)
                if style:
                    try:
                        p.style = style
                    except Exception:
                        pass
                elif ref.style:
                    p.style = ref.style
            else:
                p = doc.add_paragraph(text)
                if style:
                    try:
                        p.style = style
                    except Exception:
                        pass
            log.append(f"insert_paragraph ({len(text)} chars)")
        elif kind == "delete_paragraph":
            idx = int(op["index"])
            el = doc.paragraphs[idx]._element
            el.getparent().remove(el)
            log.append(f"delete_paragraph #{idx}")
        elif kind == "update_table_cell":
            t = doc.tables[int(op.get("table_index", 0))]
            cell = t.cell(int(op["row"]), int(op["col"]))
            if cell.paragraphs:
                _set_docx_para_preserving_style(cell.paragraphs[0], str(op.get("text") or ""))
            else:
                cell.text = str(op.get("text") or "")
            log.append(f"update_table_cell t{op.get('table_index', 0)} ({op['row']},{op['col']})")
        elif kind == "add_table_row":
            t = doc.tables[int(op.get("table_index", 0))]
            vals = op.get("values") or []
            row = t.add_row()
            for i, val in enumerate(vals[: len(row.cells)]):
                row.cells[i].text = str(val)
            log.append(f"add_table_row t{op.get('table_index', 0)}")
        elif kind == "append_section":
            blocks = []
            if op.get("heading"):
                blocks.append({"type": "heading", "level": op.get("level", 1), "text": op["heading"]})
            if op.get("body"):
                blocks.append({"type": "paragraph", "text": op["body"]})
            if op.get("bullets"):
                blocks.append({"type": "bullets", "items": op["bullets"]})
            if op.get("callout"):
                c = op["callout"]
                blocks.append({"type": "callout", **({"text": c} if isinstance(c, str) else c)})
            if op.get("table"):
                blocks.append({"type": "table", **op["table"]})
            if op.get("chart"):
                blocks.append({"type": "chart", "chart": op["chart"]})
            if op.get("blocks"):
                blocks.extend(op["blocks"])
            _append_docx_blocks(doc, blocks, theme)
            log.append(f"append_section `{op.get('heading', 'blocks')}`")
        else:
            raise ValueError(f"Unknown edit_docx operation `{kind}`")

    doc.save(str(out_path))
    return {
        "ok": True,
        "output_path": str(out_path),
        "paragraph_count": len(doc.paragraphs),
        "table_count": len(doc.tables),
        "applied": log,
    }


def _parse_page_range(spec, total_pages):
    if not spec:
        return list(range(total_pages))
    pages = []
    for part in str(spec).split(","):
        part = part.strip()
        if not part:
            continue
        if "-" in part:
            a_s, b_s = part.split("-", 1)
            a = max(1, int(a_s.strip()))
            b = min(total_pages, int(b_s.strip()))
            pages.extend(range(a - 1, b))
        else:
            p = int(part)
            if 1 <= p <= total_pages:
                pages.append(p - 1)
    seen = set()
    return [p for p in pages if not (p in seen or seen.add(p))]


def _coerce_xlsx_cell(val):
    if val is None or isinstance(val, (int, float, bool)):
        return val
    s = str(val)
    if s.startswith("="):
        return s
    st = s.strip()
    if st.startswith("'") and len(st) > 1:
        return st[1:]
    if re.fullmatch(r"-?\d+", st):
        try:
            return int(st)
        except ValueError:
            return s
    if re.fullmatch(r"-?\d+\.\d+", st):
        try:
            return float(st)
        except ValueError:
            return s
    return s


def cmd_create_xlsx(args):
    import openpyxl
    from openpyxl.styles import Alignment, Border, Font, PatternFill, Side
    from openpyxl.chart import BarChart, LineChart, PieChart, Reference
    from openpyxl.utils import get_column_letter

    out_path = Path(args["output_path"])
    out_path.parent.mkdir(parents=True, exist_ok=True)
    theme = resolve_docx_theme(args.get("theme") or "executive")
    sheets = args.get("sheets") or []
    if not sheets:
        raise ValueError("`sheets` must be a non-empty array")

    wb = openpyxl.Workbook()
    wb.remove(wb.active)

    hdr_fill = PatternFill("solid", fgColor=theme["primary"].lstrip("#"))
    alt_fill = PatternFill("solid", fgColor=theme["surface"].lstrip("#"))
    hdr_font = Font(name=theme["font"], size=11, bold=True, color="FFFFFF")
    body_font = Font(name=theme["font"], size=10.5, color=theme["text"].lstrip("#"))
    bold_font = Font(name=theme["font"], size=10.5, bold=True, color=theme["primary"].lstrip("#"))
    thin = Side(style="thin", color=theme["border"].lstrip("#"))
    cell_border = Border(left=thin, right=thin, top=thin, bottom=thin)

    for s_idx, spec in enumerate(sheets):
        raw_name = str(spec.get("name") or f"Sheet{s_idx + 1}")
        safe_name = re.sub(r'[\\/*?:\[\]]', "_", raw_name)[:31] or f"Sheet{s_idx + 1}"
        ws = wb.create_sheet(title=safe_name)
        headers = [str(h) for h in (spec.get("headers") or [])]
        rows = spec.get("rows") or []

        start_row = 1
        if headers:
            for c_idx, h in enumerate(headers, start=1):
                c = ws.cell(row=1, column=c_idx, value=h)
                c.fill = hdr_fill
                c.font = hdr_font
                c.alignment = Alignment(horizontal="center", vertical="center")
                c.border = cell_border
            ws.row_dimensions[1].height = 24
            if spec.get("freeze_header", True):
                ws.freeze_panes = "A2"
            start_row = 2

        for r_idx, row in enumerate(rows):
            excel_row = start_row + r_idx
            is_alt = (r_idx % 2 == 1)
            for c_idx, raw_val in enumerate(row, start=1):
                val = _coerce_xlsx_cell(raw_val)
                c = ws.cell(row=excel_row, column=c_idx, value=val)
                c.font = bold_font if (c_idx == 1 and isinstance(val, str) and val.lower().startswith("total")) else body_font
                c.border = cell_border
                if is_alt:
                    c.fill = alt_fill
                c.alignment = Alignment(
                    horizontal=("right" if isinstance(val, (int, float)) else "left"),
                    vertical="center",
                )

        max_cols = max([len(headers)] + [len(r) for r in rows] + [1])
        for c_idx in range(1, max_cols + 1):
            col_letter = get_column_letter(c_idx)
            max_len = len(headers[c_idx - 1]) if c_idx - 1 < len(headers) else 6
            for row in rows:
                if c_idx - 1 < len(row) and row[c_idx - 1] is not None:
                    s = str(row[c_idx - 1])
                    if not s.startswith("="):
                        max_len = max(max_len, len(s))
            ws.column_dimensions[col_letter].width = min(44, max(11, max_len + 4))

        chart_spec = spec.get("chart")
        if chart_spec and rows and len(rows[0]) >= 2:
            ctype = str(chart_spec.get("type") or "bar").lower().strip()
            ch = PieChart() if ctype == "pie" else (LineChart() if ctype == "line" else BarChart())
            ch.title = str(chart_spec.get("title") or spec.get("name") or "")
            min_r = 1 if headers else start_row
            max_r = start_row + len(rows) - 1
            data_ref = Reference(ws, min_col=2, max_col=min(max_cols, 5), min_row=min_r, max_row=max_r)
            cats_ref = Reference(ws, min_col=1, min_row=start_row, max_row=max_r)
            ch.add_data(data_ref, titles_from_data=bool(headers))
            ch.set_categories(cats_ref)
            ch.width = 14
            ch.height = 8
            anchor = f"{get_column_letter(min(max_cols + 2, 12))}2"
            ws.add_chart(ch, anchor)

    wb.save(str(out_path))
    return {
        "ok": True,
        "output_path": str(out_path),
        "sheet_count": len(wb.sheetnames),
        "sheets": wb.sheetnames,
    }


def cmd_pdf(args):
    from pypdf import PdfReader, PdfWriter

    action = str(args.get("action") or "summary").lower().strip()
    if action == "merge":
        paths = args.get("source_paths") or []
        if not paths:
            raise ValueError("`source_paths` required for pdf merge")
        out_path = Path(args["output_path"])
        out_path.parent.mkdir(parents=True, exist_ok=True)
        writer = PdfWriter()
        for sp in paths:
            reader = PdfReader(str(sp))
            for pg in reader.pages:
                writer.add_page(pg)
        with open(out_path, "wb") as f:
            writer.write(f)
        return {"ok": True, "output_path": str(out_path), "page_count": len(writer.pages), "merged": len(paths)}

    src = Path(args["source_path"])
    reader = PdfReader(str(src))
    total = len(reader.pages)
    indices = _parse_page_range(args.get("page_range"), total)

    if action == "split":
        if not indices:
            raise ValueError("`page_range` selected 0 pages")
        out_path = Path(args["output_path"])
        out_path.parent.mkdir(parents=True, exist_ok=True)
        writer = PdfWriter()
        for idx in indices:
            writer.add_page(reader.pages[idx])
        with open(out_path, "wb") as f:
            writer.write(f)
        return {"ok": True, "output_path": str(out_path), "page_count": len(writer.pages), "source_pages": total}

    max_chars = max(500, min(20000, int(args.get("max_chars") or 12000)))
    pages_out = []
    acc = 0
    for idx in (indices[:15] if action == "summary" and not args.get("page_range") else indices):
        txt = (reader.pages[idx].extract_text() or "").strip()
        if acc + len(txt) > max_chars:
            rem = max(0, max_chars - acc)
            if rem > 0:
                pages_out.append({"page": idx + 1, "text": txt[:rem] + "…", "truncated": True})
            break
        acc += len(txt)
        pages_out.append({"page": idx + 1, "text": txt})

    meta = {}
    if reader.metadata:
        for k, v in reader.metadata.items():
            if v is not None:
                meta[str(k).lstrip("/")] = str(v)[:160]
    return {
        "ok": True,
        "path": str(src),
        "page_count": total,
        "metadata": meta,
        "pages_read": len(pages_out),
        "pages": pages_out,
    }


def cmd_audit_pptx_theme(args):
    from pptx import Presentation

    prs = Presentation(str(args["path"]))
    bgs = []
    for sl in prs.slides:
        try:
            rgb = str(sl.background.fill.fore_color.rgb)
        except Exception:
            rgb = "INHERIT"
        bgs.append(rgb)
    distinct = sorted(set(bgs))
    coherent = len([c for c in distinct if c != "INHERIT"]) <= 1
    return {"ok": True, "slide_count": len(prs.slides), "backgrounds": bgs, "distinct": distinct, "coherent": coherent}


def main():
    if len(sys.argv) < 3:
        print(json.dumps({"ok": False, "error": "usage: doc_engine.py <command> <args_json_path>"}))
        sys.exit(1)
    cmd = sys.argv[1]
    args_path = sys.argv[2]
    try:
        with open(args_path, "r", encoding="utf-8") as f:
            args = json.load(f)
        handlers = {
            "create_pptx": cmd_create_pptx,
            "create_docx": cmd_create_docx,
            "create_xlsx": cmd_create_xlsx,
            "pdf": cmd_pdf,
            "inspect": cmd_inspect,
            "edit_pptx": cmd_edit_pptx,
            "edit_docx": cmd_edit_docx,
            "audit_pptx_theme": cmd_audit_pptx_theme,
        }
        fn = handlers.get(cmd)
        if fn is None:
            raise ValueError(f"Unknown command `{cmd}`")
        res = fn(args)
        print(json.dumps(res))
    except Exception as exc:
        print(json.dumps({"ok": False, "error": str(exc), "trace": traceback.format_exc()[-1200:]}))
        sys.exit(1)


if __name__ == "__main__":
    main()
