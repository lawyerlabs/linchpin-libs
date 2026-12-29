#!/usr/bin/env python3
"""Synthetic page images for the `ocr-indra` tests. All data is invented.

Usage:  python3 make_indra_fixtures.py

Writes `page_paragraphs.png` and `page_ledger.png` next to this script.
Requires Pillow and the Liberation fonts.
"""

import os
import random

from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
FONT = "/usr/share/fonts/truetype/liberation/LiberationSerif-%s.ttf"
DPI = 200
SIZE = (int(8.5 * DPI), 11 * DPI)
NAMES = ["Benoît Côté", "Kwame Eriksson", "Mairead O'Donoghue", "Giulia Iyengar"]


def font(style: str, points: float) -> ImageFont.FreeTypeFont:
    return ImageFont.truetype(FONT % style, int(points * DPI / 72))


def save(page: Image.Image, name: str) -> None:
    # 16 shades keep the files small.
    page.quantize(16).save(os.path.join(HERE, name), optimize=True)


def paragraphs(rng: random.Random) -> None:
    page = Image.new("L", SIZE, 255)
    draw = ImageDraw.Draw(page)
    text = font("Regular", 11)
    y = float(DPI)
    for number in range(1, 10):
        debt = f"${rng.randint(1, 999)},{rng.randint(0, 999):03d}.{rng.randint(0, 99):02d}"
        for line in (
            f"{number}. On July {rng.randint(1, 28)}, {rng.randint(1998, 2026)}, the "
            f"Defendant, {rng.choice(NAMES)}, acknowledged a debt of {debt}",
            f"under Court File No. CV-{rng.randint(10, 26)}-{rng.randint(10**7, 10**8 - 1)}-0000. "
            f"The Plaintiff relies on section {rng.randint(2, 99)}({rng.randint(1, 9)})",
            "of the Act, and may be reached at 416-555-0100 during regular business hours.",
            "",
        ):
            draw.text((DPI, int(y)), line, fill=20, font=text)
            y += 0.24 * DPI
    save(page, "page_paragraphs.png")


def ledger() -> None:
    page = Image.new("L", SIZE, 255)
    draw = ImageDraw.Draw(page)
    plain, bold = font("Regular", 11), font("Bold", 11)
    draw.text((DPI, int(0.65 * DPI)), "Schedule A: Rent ledger", fill=20, font=bold)
    rows = [
        ["Date", "Description", "Charge", "Payment", "Balance"],
        ["2025-01-01", "Rent", "2,184.08", "", "2,184.08"],
        ["2025-01-10", "Payment by e-transfer", "", "1,090.76", "1,093.32"],
        ["2025-01-19", "Late fee", "405.57", "", "1,498.89"],
        ["2025-01-28", "Key deposit", "75.83", "", "1,574.72"],
        ["2025-02-06", "Repair credit", "", "392.99", "1,181.73"],
    ]
    widths = [260, 400, 210, 210, 220]
    height, pad, y = 56, 12, DPI
    for i, row in enumerate(rows):
        x = DPI
        style = bold if i == 0 else plain
        for j, (cell, width) in enumerate(zip(row, widths)):
            shift = width - pad - draw.textlength(cell, font=style) if j > 1 else pad
            draw.text((x + shift, y + pad), cell, fill=20, font=style)
            draw.rectangle([x, y, x + width, y + height], outline=40, width=2)
            x += width
        y += height
    save(page, "page_ledger.png")


paragraphs(random.Random(7))
ledger()
