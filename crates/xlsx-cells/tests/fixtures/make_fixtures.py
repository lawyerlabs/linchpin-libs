"""Generate first-party synthetic XLSX fixtures with Python's standard library."""

from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).parent
PARTS = {
    "[Content_Types].xml": '''<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>''',
    "_rels/.rels": '''<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>''',
    "xl/workbook.xml": '''<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<sheets><sheet name="Synthetic" sheetId="1" r:id="rId1"/></sheets></workbook>''',
    "xl/_rels/workbook.xml.rels": '''<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>''',
}


def write(name, cells, rows=None):
    rows = rows or f'<row r="1">{cells}</row>'
    sheet = f'''<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>{rows}</sheetData></worksheet>'''
    with ZipFile(ROOT / name, "w", compression=ZIP_DEFLATED) as archive:
        for path, value in PARTS.items():
            archive.writestr(ZipInfo(path, (2020, 1, 1, 0, 0, 0)), value)
        archive.writestr(ZipInfo("xl/worksheets/sheet1.xml", (2020, 1, 1, 0, 0, 0)), sheet)


def write_date1904():
    """1904-system workbook: date-styled serial 61.5, ambiguous if epoch assumed."""
    workbook = PARTS["xl/workbook.xml"].replace(
        "<sheets>",
        '<workbookPr date1904="1"/><sheets>',
    )
    styles = '''<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<numFmts count="1"><numFmt numFmtId="164" formatCode="yyyy-mm-dd"/></numFmts>
<fonts count="1"><font/></fonts>
<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>
<borders count="1"><border/></borders>
<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
<cellXfs count="1"><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs>
<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>
</styleSheet>'''
    sheet = '''<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData><row r="1"><c r="A1" s="0"><v>61.5</v></c></row></sheetData></worksheet>'''
    content_types = PARTS["[Content_Types].xml"].replace(
        "</Types>",
        '<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>',
    )
    relationships = PARTS["xl/_rels/workbook.xml.rels"].replace(
        "</Relationships>",
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>',
    )
    overrides = {
        "xl/workbook.xml": workbook,
        "[Content_Types].xml": content_types,
        "xl/_rels/workbook.xml.rels": relationships,
    }
    with ZipFile(ROOT / "date1904-serial.xlsx", "w", compression=ZIP_DEFLATED) as archive:
        for path, value in PARTS.items():
            archive.writestr(
                ZipInfo(path, (2020, 1, 1, 0, 0, 0)),
                overrides.get(path, value),
            )
        archive.writestr(ZipInfo("xl/styles.xml", (2020, 1, 1, 0, 0, 0)), styles)
        archive.writestr(ZipInfo("xl/worksheets/sheet1.xml", (2020, 1, 1, 0, 0, 0)), sheet)


if __name__ == "__main__":
    write_date1904()
    write("offset-date.xlsx", '<c r="A1" t="d"><v>2025-03-01T12:00:00+05:00</v></c>')
    write("duplicate-cell.xlsx", '<c r="A1"><v>1</v></c><c r="A1"><v>2</v></c>')
    write("wrong-row.xlsx", '<c r="A2"><v>1</v></c>')
    write("shared-formula.xlsx", "", '<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A2">1+1</f><v>2</v></c></row><row r="2"><c r="A2"><f t="shared" si="0"/><v>2</v></c></row>')
