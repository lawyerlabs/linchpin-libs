#!/usr/bin/env python3
"""Synthetic fixtures for the doc-convert `ocr` feature tests.

Renders a few small scanned-style images and packs them into PDFs that
hold no text layer, so the OCR path is exercised without any real
document. Everything here is synthetic (no client data) and deterministic.

Usage:  python3 make_ocr_fixtures.py

Outputs land in `out/` next to this script (gitignored). Requires Pillow.
"""

import io
import os

import PIL.Image
import PIL.ImageDraw
import PIL.ImageFont

from make_fixtures import para, picture, write_docx

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "out")

# Fonts: DejaVu ships with most Linux distros; fall back to PIL default.
FONT_DIRS = ["/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/TTF"]


def _font(bold: bool, size: int) -> PIL.ImageFont.FreeTypeFont:
    for d in FONT_DIRS:
        name = "DejaVuSans-Bold.ttf" if bold else "DejaVuSans.ttf"
        path = os.path.join(d, name)
        if os.path.exists(path):
            return PIL.ImageFont.truetype(path, size)
    return PIL.ImageFont.load_default(size=size)


# A short synthetic "legal agreement" page, in image pixels (top-left origin).
PAGE_W, PAGE_H = 1240, 1754
LINES = [
    ("SAMPLE AGREEMENT", True),
    ("", False),
    ("This Agreement is entered into by Sample Holdings Inc", False),
    ("and John Q. Sample as of the Effective Date.", False),
    ("", False),
    ("1. Consideration. The parties agree to the terms", False),
    ("set out herein for the sum of $4,250.00.", False),
    ("", False),
    ("2. Term. This Agreement shall remain in effect", False),
    ("until terminated in writing by either party.", False),
    ("", False),
    ("Signed:  Sample Holdings Inc", False),
]

# A short synthetic invoice, in image pixels.
INV_W, INV_H = 1240, 1754
INVOICE_LINES = [
    ("INVOICE", True),
    ("Invoice No: 2024-001", False),
    ("Date: 2024-05-01", False),
    ("Due: 2024-05-31", False),
    ("Bill to: Acme Corporation", False),
    ("", False),
    ("Consulting  150.00", False),
    ("Tax  19.50", False),
    ("Total  169.50", True),
]

# The tiny logo text must never be OCR'd on the mixed page.
LOGO_TEXT = "ACMELOGO"


def render(lines, w, h, margin=60, line_h=64):
    img = PIL.Image.new("RGB", (w, h), "white")
    d = PIL.ImageDraw.Draw(img)
    y = margin
    for text, bold in lines:
        if text:
            d.text((margin, y), text, fill="black", font=_font(bold, 40 if bold else 34))
        y += line_h
    return img


def render_logo():
    img = PIL.Image.new("RGB", (48, 48), "white")
    d = PIL.ImageDraw.Draw(img)
    d.text((2, 2), LOGO_TEXT, fill="black", font=_font(False, 8))
    return img


def write_pdf(path, images_with_matrices, page_w, page_h, typed=()):
    """Write a one-page PDF drawing each image at (x, y, w, h) in points.

    `images_with_matrices` is a list of (jpeg_bytes, w, h, x, y, w_pts, h_pts).
    `typed` is native text, as (x, y, size, text) tuples.
    """
    objs = []
    objs.append(b"<< /Type /Catalog /Pages 2 0 R >>")
    objs.append(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
    xobj_names = []
    content = []
    for i, (jpeg, iw, ih, x, y, wp, hp) in enumerate(images_with_matrices, start=1):
        name = f"Im{i}"
        xobj_names.append(name)
        content.append(f"q {wp:.2f} 0 0 {hp:.2f} {x:.2f} {y:.2f} cm /{name} Do Q")
    res = "<< /XObject << " + " ".join(f"/{n} {4 + i} 0 R" for i, n in enumerate(xobj_names)) + " >> "
    res += "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>"
    for x, y, size, text in typed:
        content.append(f"BT /F1 {size} Tf {x} {y} Td ({text}) Tj ET")
    objs.append(
        (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.2f} {page_h:.2f}] "
            f"/Resources {res} /Contents {4 + len(images_with_matrices)} 0 R >>"
        ).encode("ascii")
    )
    for i, (jpeg, iw, ih, _x, _y, _wp, _hp) in enumerate(images_with_matrices):
        objs.append(
            (
                f"<< /Type /XObject /Subtype /Image /Width {iw} /Height {ih} "
                f"/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode "
                f"/Length {len(jpeg)} >>\nstream\n"
            ).encode("ascii")
            + jpeg
            + b"\nendstream"
        )
    content_bytes = "\n".join(content).encode("ascii")
    objs.append(b"<< /Length %d >>\nstream\n%s\nendstream" % (len(content_bytes), content_bytes))

    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for i, body in enumerate(objs, start=1):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % i + body + b"\nendobj\n"
    xref_off = len(out)
    n = len(objs) + 1
    out += b"xref\n0 %d\n0000000000 65535 f \n" % n
    for off in offsets[1:]:
        out += b"%010d 00000 n \n" % off
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (n, xref_off)
    with open(path, "wb") as f:
        f.write(bytes(out))


def jpeg(img):
    b = io.BytesIO()
    img.save(b, "JPEG", quality=90)
    return b.getvalue()


def main():
    os.makedirs(OUT, exist_ok=True)

    # 1. Single-image scanned PDF (no text layer).
    scan = render(LINES, PAGE_W, PAGE_H)
    scan.save(os.path.join(OUT, "scan.pdf"), "PDF", resolution=150.0)

    # 2. Two-tile page: the same page split into two XObjects.
    mid = PAGE_H // 2
    write_pdf(
        os.path.join(OUT, "tiled.pdf"),
        [
            (jpeg(scan.crop((0, 0, PAGE_W, mid))), PAGE_W, mid, 0, mid, PAGE_W, mid),
            (jpeg(scan.crop((0, mid, PAGE_W, PAGE_H))), PAGE_W, PAGE_H - mid, 0, 0, PAGE_W, PAGE_H - mid),
        ],
        PAGE_W,
        PAGE_H,
    )

    # 3. Standalone invoice PNG.
    inv = render(INVOICE_LINES, INV_W, INV_H)
    inv.save(os.path.join(OUT, "invoice.png"), "PNG")

    # 4. Mixed page: a real text image plus a tiny logo below the OCR
    #    minimum area. The logo must be skipped, not OCR'd.
    logo = render_logo()
    write_pdf(
        os.path.join(OUT, "tiny.pdf"),
        [
            (jpeg(scan), PAGE_W, PAGE_H, 0, 0, PAGE_W, PAGE_H),
            (jpeg(logo), 48, 48, 100, 20, 48, 48),
        ],
        PAGE_W,
        PAGE_H,
    )

    # 5. The same scan with a Bates number typed at the foot. The typed text
    #    must not hide the scan.
    write_pdf(
        os.path.join(OUT, "stamped.pdf"),
        [(jpeg(scan), PAGE_W, PAGE_H, 0, 0, PAGE_W, PAGE_H)],
        PAGE_W,
        PAGE_H,
        typed=[(1000, 40, 18, "ABC000123")],
    )

    # 6. A typed page, and a Word file, with a picture of a receipt.
    receipt = render([("RECEIPT", True), ("Paid by Sample Holdings Inc", False),
                      ("Total $1,250.00", False)], 900, 300)
    clause = "The Tenant paid the invoice, and the receipt is on this page."
    write_pdf(
        os.path.join(OUT, "receipt.pdf"),
        [(jpeg(receipt), 900, 300, 72, 300, 300, 100)],
        612,
        792,
        typed=[(72, 700 - 20 * i, 12, clause) for i in range(5)],
    )
    png = io.BytesIO()
    receipt.save(png, "PNG")
    write_docx(os.path.join(OUT, "receipt.docx"), para(clause) + picture(), png.getvalue())

    print("wrote:", ", ".join(sorted(os.listdir(OUT))))


if __name__ == "__main__":
    main()
