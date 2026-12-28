#!/usr/bin/env python3
"""Generate synthetic doc-convert fixtures. Our own work; stdlib only.

text.pdf  - two pages, Base14 Helvetica text layer: a 24pt heading and
            12pt body lines on page 1, one body line on page 2.
doc.docx  - Heading 1, two paragraphs, a bullet list, a numbered list
            and a 3-row x 2-column table.
empty.pdf - a valid one-page PDF with an empty content stream.
oversize.docx - a DOCX whose document.xml text exceeds DOCX_LIMITS
            text_chars (4 Mi chars); must be rejected, not truncated.
scans.pdf - page 1 is text, page 2 is a full-page image, page 3 is a
            full-page image with a typed stamp. The image is blank: these
            pages test the report of an unread image, not OCR.
locked.pdf - a PDF with an /Encrypt entry that no empty password opens.
picture.docx - one paragraph and a blank picture, large enough for OCR.
tracked.docx - one paragraph with a tracked deletion and insertion.
"""
import os
import struct
import zipfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def write_pdf(path, pages, trailer=""):
    """pages: list of content-stream byte strings (one per page).

    Layout: 1 Catalog, 2 Pages, then per-page (page, content) pairs,
    then the shared Helvetica font object."""
    font_num = 3 + 2 * len(pages)
    image_num = font_num + 1
    out_objs = {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
    }
    for i, content in enumerate(pages):
        page_num = 3 + 2 * i
        content_num = page_num + 1
        out_objs[page_num] = (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
            f"/Resources << /Font << /F1 {font_num} 0 R >> "
            f"/XObject << /Im1 {image_num} 0 R >> >> "
            f"/Contents {content_num} 0 R >>"
        ).encode()
        out_objs[content_num] = (
            b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream"
        )
    out_objs[font_num] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"
    # A blank 1000 x 1000 one-bit image, for the pages that draw /Im1.
    pixels = zlib.compress(b"\xff" * (125 * 1000), 9)
    out_objs[image_num] = (
        b"<< /Type /XObject /Subtype /Image /Width 1000 /Height 1000 "
        b"/ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /FlateDecode "
        b"/Length %d >>\nstream\n" % len(pixels) + pixels + b"\nendstream"
    )
    # Fix Kids to the rebuilt page numbers.
    kids = " ".join(f"{3 + 2 * i} 0 R" for i in range(len(pages)))
    out_objs[2] = f"<< /Type /Pages /Kids [{kids}] /Count {len(pages)} >>".encode()

    data = bytearray(b"%PDF-1.4\n")
    offsets = {}
    for num in sorted(out_objs):
        offsets[num] = len(data)
        data += f"{num} 0 obj\n".encode() + out_objs[num] + b"\nendobj\n"
    xref_pos = len(data)
    data += f"xref\n0 {max(out_objs) + 1}\n".encode()
    data += b"0000000000 65535 f \n"
    for num in range(1, max(out_objs) + 1):
        data += f"{offsets[num]:010d} 00000 n \n".encode()
    data += (f"trailer\n<< /Size {max(out_objs) + 1} /Root 1 0 R {trailer}>>\n"
             f"startxref\n{xref_pos}\n%%EOF\n").encode()
    with open(path, "wb") as f:
        f.write(data)


def pdf_text(lines):
    """lines: list of (size, text)."""
    out = []
    y = 720
    for size, text in lines:
        safe = text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
        out.append(f"BT /F1 {size} Tf 72 {y} Td ({safe}) Tj ET")
        y -= size + 8
    return "\n".join(out).encode()


def para(text, style=None, num_id=None):
    ppr = ""
    if style:
        ppr += f'<w:pStyle w:val="{style}"/>'
    if num_id is not None:
        ppr += f'<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{num_id}"/></w:numPr>'
    ppr = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    return f'<w:p>{ppr}<w:r><w:t xml:space="preserve">{esc(text)}</w:t></w:r></w:p>'


def table(rows):
    trs = []
    for row in rows:
        cells = "".join(
            f'<w:tc><w:p><w:r><w:t xml:space="preserve">{esc(c)}</w:t></w:r></w:p></w:tc>'
            for c in row
        )
        trs.append(f"<w:tr>{cells}</w:tr>")
    return f'<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/></w:tblPr>{"".join(trs)}</w:tbl>'


CONTENT_TYPES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>
</Types>"""

RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"""

STYLES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/></w:style>
</w:styles>"""

NUMBERING = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:abstractNum w:abstractNumId="0"><w:nsid w:val="0"/><w:multiLevelType w:val="hybridMultilevel"/>
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="\\u2022"/></w:lvl></w:abstractNum>
<w:abstractNum w:abstractNumId="1"><w:nsid w:val="1"/><w:multiLevelType w:val="hybridMultilevel"/>
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"""


DOC_RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
</Relationships>"""


def blank_png(w, h):
    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data)))
    rows = (b"\0" + b"\xff" * ((w + 7) // 8)) * h
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 1, 0, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def picture():
    """A paragraph that holds the picture of write_docx(..., png)."""
    a = "http://schemas.openxmlformats.org/drawingml/2006"
    return (f'<w:p><w:r><w:drawing><wp:inline xmlns:wp="{a}/wordprocessingDrawing">'
            '<wp:extent cx="2743200" cy="914400"/><wp:docPr id="1" name="Picture 1"/>'
            f'<a:graphic xmlns:a="{a}/main"><a:graphicData uri="{a}/picture">'
            f'<pic:pic xmlns:pic="{a}/picture"><pic:nvPicPr><pic:cNvPr id="1" name="p"/>'
            '<pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'r:embed="rId3"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>'
            '</wp:inline></w:drawing></w:r></w:p>')


def write_docx(path, body_xml, png=None):
    doc = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
           '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
           f'<w:body>{body_xml}</w:body></w:document>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES if png is None else CONTENT_TYPES.replace(
            "<Override", '<Default Extension="png" ContentType="image/png"/>\n<Override', 1))
        z.writestr("_rels/.rels", RELS)
        z.writestr("word/document.xml", doc)
        rels = DOC_RELS
        if png is not None:
            rels = rels.replace("</Relationships>", (
                '<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument'
                '/2006/relationships/image" Target="media/image1.png"/>\n</Relationships>'))
            z.writestr("word/media/image1.png", png)
        z.writestr("word/_rels/document.xml.rels", rels)
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/numbering.xml", NUMBERING)


def main():
    write_pdf(os.path.join(HERE, "text.pdf"), [
        pdf_text([(24, "Sample Agreement"), (12, "This agreement is between Sample Holdings Inc"),
                  (12, "and John Q. Sample of Toronto."), (12, "The client shall pay $4,250.00.")]),
        pdf_text([(12, "Second page body text follows here.")]),
    ])
    write_pdf(os.path.join(HERE, "empty.pdf"), [b""])
    scan = b"q 612 0 0 792 0 0 cm /Im1 Do Q\n"
    write_pdf(os.path.join(HERE, "scans.pdf"), [
        pdf_text([(12, "The first page is typed text.")]),
        scan,
        scan + b"BT /F1 9 Tf 480 20 Td (ABC000123) Tj ET",
    ])
    write_pdf(
        os.path.join(HERE, "locked.pdf"),
        [pdf_text([(12, "This text is not readable.")])],
        f"/ID [<{'00' * 16}> <{'00' * 16}>] /Encrypt << /Filter /Standard /V 2 /R 3 "
        f"/Length 128 /P -4 /O <{'11' * 32}> /U <{'22' * 32}> >> ",
    )
    tracked = ('<w:p><w:r><w:t xml:space="preserve">The rent is </w:t></w:r>'
               '<w:del w:id="1" w:author="A"><w:r><w:delText>$4,250.00</w:delText></w:r></w:del>'
               '<w:ins w:id="2" w:author="A"><w:r><w:t>$4,900.00</w:t></w:r></w:ins>'
               '<w:r><w:t xml:space="preserve"> a month.</w:t></w:r></w:p>')
    write_docx(os.path.join(HERE, "tracked.docx"), tracked)
    write_docx(os.path.join(HERE, "picture.docx"),
               para("The receipt is below.") + picture(), blank_png(1000, 400))
    body = "".join([
        para("Sample Memorandum", style="Heading1"),
        para("This memorandum summarises the sample terms."),
        para("First bullet item", num_id=1),
        para("Second bullet item", num_id=1),
        para("First numbered item", num_id=2),
        para("Second numbered item", num_id=2),
        table([["Item", "Amount"], ["Consulting", "150.00"], ["Total", "150.00"]]),
    ])
    write_docx(os.path.join(HERE, "doc.docx"), body)
    # 5 Mi chars of body text: above the 4 Mi text_chars policy.
    write_docx(os.path.join(HERE, "oversize.docx"),
               para("x" * (5 << 20)))


if __name__ == "__main__":
    main()
