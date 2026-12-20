//! Source cell-type validation over raw OPC/XML, after the engine parse.
//!
//! `office_oxide` 0.1.17 can coerce some source `c@t` values (invalid
//! booleans, bad numerics, out-of-range shared-string indices). This module
//! independently re-resolves every worksheet using the engine's fixed
//! paths and literal relative resolution (identity taken from the engine's
//! `xlsx.workbook` metadata) and validates
//! each worksheet's cell types with `quick_xml::NsReader`. It reports facts
//! only; it does not interpret calendars, shared-string contents or styles.
//! Successful results still carry `unassessed_content = true`.

use std::collections::HashSet;
use std::io::{Cursor, Read};

use office_oxide::core::opc::PartName;
use office_oxide::core::relationships::{Relationships, TargetMode, rel_types};
use office_oxide::xlsx::workbook::WorkbookInfo;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
use zip::ZipArchive;

use crate::ReadError;

const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const MAX_ENTRIES: usize = 1_000;
const MAX_PART_BYTES: usize = 8 << 20;
const MAX_TOTAL_DECOMPRESSED: usize = 32 << 20;
const MAX_DEPTH: usize = 64;

/// Structural SpreadsheetML elements whose namespace must be the main one.
const STRUCTURAL: &[&str] = &[
    "worksheet",
    "sheetData",
    "si",
    "row",
    "c",
    "v",
    "f",
    "is",
    "t",
    "r",
    "dimension",
    "sheetPr",
    "pageSetup",
    "pageMargins",
    "mergeCells",
    "mergeCell",
    "hyperlinks",
    "hyperlink",
    "cols",
    "col",
    "sheetViews",
    "sheetView",
    "selection",
    "sheetFormatPr",
    "extLst",
    "ext",
];

fn damaged(reason: impl Into<String>) -> ReadError {
    ReadError::Damaged {
        reason: reason.into(),
    }
}
fn unsupported(reason: impl Into<String>) -> ReadError {
    ReadError::Unsupported {
        reason: reason.into(),
    }
}

pub(crate) fn validate_source_types(
    input: &[u8],
    workbook: &WorkbookInfo,
    shared_count: usize,
) -> Result<(), ReadError> {
    if workbook.sheets.is_empty() {
        return Err(unsupported("workbook declares no sheets"));
    }
    if workbook.sheets.len() > crate::MAX_SHEETS {
        return Err(ReadError::TooLarge {
            len: workbook.sheets.len(),
            max: crate::MAX_SHEETS,
        });
    }
    let mut archive = ZipArchive::new(Cursor::new(input.to_vec()))
        .map_err(|e| damaged(format!("zip open: {e}")))?;
    if archive.len() > MAX_ENTRIES {
        return Err(ReadError::TooLarge {
            len: archive.len(),
            max: MAX_ENTRIES,
        });
    }
    // Case-insensitive entry index: reject duplicate/ambiguous names outright.
    let mut by_lower: std::collections::HashMap<String, String> = Default::default();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| damaged(format!("zip entry {i}: {e}")))?;
        let name = file
            .name()
            .map_err(|e| damaged(format!("zip entry {i} name: {e}")))?
            .into_owned();
        if file.encrypted() {
            return Err(unsupported(format!("encrypted zip entry {name:?}")));
        }
        match file.compression() {
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated => {}
            other => return Err(unsupported(format!("zip entry {name:?} uses {other:?}"))),
        }
        if file.is_dir() {
            check_part_name(name.trim_end_matches('/'))?;
            continue;
        }
        check_part_name(&name)?;
        if by_lower
            .insert(name.to_ascii_lowercase(), name.clone())
            .is_some()
        {
            return Err(damaged(format!("duplicate/ambiguous zip entry {name:?}")));
        }
    }

    let mut total = 0usize;
    let mut read_part =
        |archive: &mut ZipArchive<Cursor<Vec<u8>>>, part: &str| -> Result<Vec<u8>, ReadError> {
            let zip_name = part.trim_start_matches('/');
            let actual = by_lower
                .get(&zip_name.to_ascii_lowercase())
                .ok_or_else(|| damaged(format!("missing part {part:?}")))?
                .clone();
            let mut file = archive
                .by_name(&actual)
                .map_err(|e| damaged(format!("missing part {actual:?}: {e}")))?;
            let mut buf = Vec::new();
            file.by_ref()
                .take(MAX_PART_BYTES as u64 + 1)
                .read_to_end(&mut buf)
                .map_err(|e| damaged(format!("reading part {actual:?}: {e}")))?;
            if buf.len() > MAX_PART_BYTES {
                return Err(ReadError::TooLarge {
                    len: buf.len(),
                    max: MAX_PART_BYTES,
                });
            }
            total = total.saturating_add(buf.len());
            if total > MAX_TOTAL_DECOMPRESSED {
                return Err(ReadError::TooLarge {
                    len: total,
                    max: MAX_TOTAL_DECOMPRESSED,
                });
            }
            Ok(buf)
        };

    // Engine reads fixed parts only (xlsx/mod.rs from_zip): xl/workbook.xml,
    // xl/_rels/workbook.xml.rels, xl/sharedStrings.xml. Package rels are
    // ignored by the engine, so they cannot select a different workbook here.
    let _ = read_part(&mut archive, "xl/workbook.xml")?;
    let rels_bytes = read_part(&mut archive, "xl/_rels/workbook.xml.rels")?;
    let wb_rels = parse_rels(&rels_bytes, "workbook relationships")?;
    if !wb_rels.duplicate_ids().is_empty() {
        return Err(damaged(format!(
            "duplicate relationship Id(s) in workbook rels: {:?}",
            wb_rels.duplicate_ids()
        )));
    }
    let mut seen_targets: HashSet<String> = Default::default();
    let mut seen_rel_ids: HashSet<&str> = Default::default();
    let mut total_cells = 0usize;
    for sheet in &workbook.sheets {
        if !seen_rel_ids.insert(sheet.rel_id.as_str()) {
            return Err(damaged(format!(
                "sheet {:?} reuses relationship Id {:?}",
                sheet.name, sheet.rel_id
            )));
        }
        let rel = wb_rels.get_by_id(&sheet.rel_id).ok_or_else(|| {
            damaged(format!(
                "sheet {:?}: missing relationship {:?}",
                sheet.name, sheet.rel_id
            ))
        })?;
        if rel.target_mode != TargetMode::Internal {
            return Err(damaged(format!(
                "sheet {:?}: external relationship {:?}",
                sheet.name, sheet.rel_id
            )));
        }
        if rel.rel_type != rel_types::WORKSHEET {
            return Err(damaged(format!(
                "sheet {:?}: relationship type is not worksheet",
                sheet.name
            )));
        }
        let target = rel.target.as_ref();
        if target.contains(['%', '\\']) || target.starts_with('/') {
            return Err(unsupported("ambiguous worksheet relationship target"));
        }
        let part = PartName::new("/xl/workbook.xml")
            .and_then(|base| base.resolve_relative(target))
            .map_err(|e| damaged(format!("worksheet target: {e}")))?;
        let part = part.as_str().trim_start_matches('/').to_owned();
        if !seen_targets.insert(part.as_str().to_ascii_lowercase()) {
            return Err(damaged(format!(
                "duplicate worksheet target {:?}",
                part.as_str()
            )));
        }
        if !by_lower.contains_key(&part.to_ascii_lowercase()) {
            return Err(damaged(format!(
                "sheet {:?}: resolved part {part:?} missing (engine would fall back to an index guess)",
                sheet.name
            )));
        }
        let bytes = read_part(&mut archive, &part)?;
        total_cells = validate_worksheet(&bytes, shared_count, total_cells, &sheet.name)?;
    }
    let _ = total_cells;
    Ok(())
}

fn parse_rels(bytes: &[u8], what: &str) -> Result<Relationships, ReadError> {
    Relationships::parse(bytes).map_err(|e| damaged(format!("{what}: {e}")))
}

fn check_part_name(name: &str) -> Result<(), ReadError> {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(damaged(format!("unsafe zip entry name {name:?}")));
    }
    Ok(())
}

fn check_encoding(bytes: &[u8]) -> Result<(), ReadError> {
    if std::str::from_utf8(bytes).is_err() {
        return Err(damaged("XML part is not valid UTF-8"));
    }
    // The parser handles UTF-8 only; inspect the declaration, not document text.
    let mut reader = quick_xml::Reader::from_reader(bytes);
    if let Event::Decl(declaration) = reader
        .read_event()
        .map_err(|e| damaged(format!("XML declaration: {e}")))?
        && let Some(encoding) = declaration.encoding()
    {
        let encoding = encoding.map_err(|e| damaged(format!("XML encoding: {e}")))?;
        if !encoding.eq_ignore_ascii_case("utf-8") && !encoding.eq_ignore_ascii_case("utf8") {
            return Err(unsupported(format!(
                "unsupported XML encoding {encoding:?}"
            )));
        }
    }
    Ok(())
}

fn ns_reader(bytes: &[u8]) -> Result<NsReader<&[u8]>, ReadError> {
    check_encoding(bytes)?;
    let mut reader = NsReader::from_reader(bytes);
    reader.config_mut().check_end_names = true;
    Ok(reader)
}

struct CellState {
    t: Option<String>,
    saw_v: bool,
    saw_f: bool,
    saw_is: bool,
    v_text: String,
    in_v: bool,
    in_f: bool,
    in_is: bool,
}

fn validate_worksheet(
    bytes: &[u8],
    shared_count: usize,
    mut total_cells: usize,
    sheet_name: &str,
) -> Result<usize, ReadError> {
    let mut reader = ns_reader(bytes)?;
    let mut stack: Vec<(String, String)> = Vec::new(); // (local, ns)
    let mut cell: Option<CellState> = None;
    let mut root_seen = false;
    loop {
        let (res, event) = reader
            .read_resolved_event()
            .map_err(|e| damaged(format!("sheet {sheet_name:?} XML: {e}")))?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let is_empty = matches!(event, Event::Empty(_));
                let ns = match res {
                    ResolveResult::Bound(ns) => ns.as_ref().to_owned(),
                    ResolveResult::Unbound => return Err(damaged("element without namespace")),
                    ResolveResult::Unknown(p) => {
                        return Err(damaged(format!("unknown namespace prefix {p:?}")));
                    }
                };
                let local = e.name().local_name().as_ref().to_owned();
                if stack.is_empty() {
                    root_seen = true;
                    if local != "worksheet" || ns != MAIN_NS {
                        return Err(damaged(format!(
                            "sheet {sheet_name:?}: root is not a main-namespace <worksheet>"
                        )));
                    }
                } else if ns != MAIN_NS && STRUCTURAL.contains(&local.as_str()) {
                    return Err(damaged(format!(
                        "sheet {sheet_name:?}: <{local}> in wrong namespace"
                    )));
                }
                if let Some((parent, _)) = stack.last() {
                    let ok = match local.as_str() {
                        "c" => parent == "row",
                        "row" => parent == "sheetData",
                        "sheetData" => parent == "worksheet",
                        "v" | "f" | "is" => parent == "c",
                        _ => true,
                    };
                    if !ok {
                        return Err(damaged(format!(
                            "sheet {sheet_name:?}: <{local}> not directly inside <{parent}>"
                        )));
                    }
                    if matches!(parent.as_str(), "v" | "f") {
                        return Err(damaged(format!(
                            "sheet {sheet_name:?}: child <{local}> inside <{parent}>"
                        )));
                    }
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(damaged(format!(
                        "sheet {sheet_name:?}: XML nesting too deep"
                    )));
                }
                if local == "c" && stack.iter().any(|(l, _)| l == "c") {
                    return Err(damaged(format!("sheet {sheet_name:?}: nested <c>")));
                }
                if local == "c" {
                    total_cells += 1;
                    if total_cells > crate::MAX_CELLS {
                        return Err(ReadError::TooManyCells {
                            max: crate::MAX_CELLS,
                        });
                    }
                    let mut st = CellState {
                        t: None,
                        saw_v: false,
                        saw_f: false,
                        saw_is: false,
                        v_text: String::new(),
                        in_v: false,
                        in_f: false,
                        in_is: false,
                    };
                    let mut seen_attrs: HashSet<String> = HashSet::new();
                    for attr in e.attributes() {
                        let a = attr.map_err(|err| {
                            damaged(format!("sheet {sheet_name:?} <c> attribute: {err}"))
                        })?;
                        // Engine matches raw attribute keys ("t", "r", "s");
                        // a prefixed or namespaced spelling is invisible to
                        // it, so any such key is ambiguous here.
                        if a.key.as_ref().contains(':')
                            || !seen_attrs.insert(a.key.as_ref().to_owned())
                        {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: prefixed or duplicate <c> attribute {:?}",
                                a.key.as_ref()
                            )));
                        }
                        let name: &str = a.key.as_ref();
                        if name == "t" {
                            st.t = Some(
                                a.normalized_value(quick_xml::XmlVersion::Explicit1_0)
                                    .map_err(|err| damaged(err.to_string()))?
                                    .into_owned(),
                            );
                        } else if name == "r" || name == "s" {
                            // presence only; coordinates are checked by the engine
                        } else {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: unexpected <c> attribute {:?}",
                                name
                            )));
                        }
                    }
                    match st.t.as_deref() {
                        None | Some("n" | "s" | "str" | "b" | "e" | "inlineStr") => {}
                        Some("d") => {
                            return Err(unsupported(format!(
                                "sheet {sheet_name:?}: explicit date cell (t=\"d\")"
                            )));
                        }
                        Some(other) => {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: unknown cell type {other:?}"
                            )));
                        }
                    }
                    cell = Some(st);
                }
                if matches!(local.as_str(), "v" | "f" | "is") {
                    for attr in e.attributes() {
                        let a = attr.map_err(|err| {
                            damaged(format!("sheet {sheet_name:?} <{local}> attribute: {err}"))
                        })?;
                        if a.key.as_ref().contains(':') {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: prefixed <{local}> attribute {:?}",
                                a.key.as_ref()
                            )));
                        }
                    }
                }
                if let Some(st) = cell.as_mut() {
                    match local.as_str() {
                        "v" => {
                            if st.saw_v {
                                return Err(damaged("duplicate <v> in cell"));
                            }
                            st.saw_v = true;
                            st.in_v = !is_empty;
                        }
                        "f" => {
                            if st.saw_f {
                                return Err(damaged("duplicate <f> in cell"));
                            }
                            st.saw_f = true;
                            st.in_f = !is_empty;
                        }
                        "is" => {
                            if st.saw_is {
                                return Err(damaged("duplicate <is> in cell"));
                            }
                            st.saw_is = true;
                            st.in_is = !is_empty;
                        }
                        _ => {}
                    }
                }
                if !is_empty {
                    stack.push((local.clone(), ns));
                } else if let Some(st) = cell.as_mut() {
                    // Empty <v/>/<f/>/<is/> still count as present.
                    if local == "v" {
                        st.in_v = false;
                    }
                    if local == "f" {
                        st.in_f = false;
                    }
                    if local == "is" {
                        st.in_is = false;
                    }
                }
                if is_empty && local == "c" {
                    finish_cell(cell.take(), shared_count, sheet_name)?;
                }
            }
            Event::End(e) => {
                let local = e.name().local_name().as_ref().to_owned();
                let Some((top, _)) = stack.pop() else {
                    return Err(damaged(format!("sheet {sheet_name:?}: stray </{local}>")));
                };
                if top != local {
                    return Err(damaged(format!(
                        "sheet {sheet_name:?}: </{local}> closes <{top}>"
                    )));
                }
                if let Some(st) = cell.as_mut() {
                    match local.as_str() {
                        "v" => st.in_v = false,
                        "f" => st.in_f = false,
                        "is" => st.in_is = false,
                        "c" => {
                            finish_cell(cell.take(), shared_count, sheet_name)?;
                        }
                        _ => {}
                    }
                }
            }
            Event::Text(t) => {
                if let Some(st) = cell.as_mut()
                    && st.in_v
                {
                    st.v_text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(st) = cell.as_mut()
                    && st.in_v
                {
                    st.v_text.push_str(
                        &office_oxide::core::xml::resolve_general_ref(&reference)
                            .map_err(|e| damaged(format!("sheet {sheet_name:?}: {e}")))?,
                    );
                }
            }
            Event::CData(value) => {
                if let Some(st) = cell.as_mut()
                    && st.in_v
                {
                    st.v_text.push_str(value.as_ref());
                }
            }
            Event::PI(_) | Event::DocType(_) => {
                if let Some(st) = cell.as_mut()
                    && (st.in_v || st.in_f || st.in_is)
                {
                    return Err(damaged(format!(
                        "sheet {sheet_name:?}: PI or doctype inside cell value"
                    )));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !root_seen || !stack.is_empty() || cell.is_some() {
        return Err(damaged(format!("sheet {sheet_name:?}: unclosed XML")));
    }
    Ok(total_cells)
}

fn finish_cell(
    cell: Option<CellState>,
    shared_count: usize,
    sheet_name: &str,
) -> Result<(), ReadError> {
    let Some(st) = cell else { return Ok(()) };
    let t = st.t.as_deref().unwrap_or("n");
    if t == "e" && !st.saw_v {
        return Err(damaged(format!(
            "sheet {sheet_name:?}: error cell without value"
        )));
    }
    match t {
        "inlineStr" => {
            if !st.saw_is || st.saw_v {
                return Err(damaged(format!(
                    "sheet {sheet_name:?}: inlineStr cell without <is> or with <v>"
                )));
            }
        }
        _ => {
            if st.saw_is {
                return Err(damaged(format!(
                    "sheet {sheet_name:?}: <is> on non-inlineStr cell"
                )));
            }
            if st.saw_v {
                let text = st.v_text.trim();
                match t {
                    "b" => {
                        if !matches!(text, "0" | "1" | "true" | "false") {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: invalid boolean value {text:?}"
                            )));
                        }
                    }
                    "s" => {
                        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: invalid shared-string index {text:?}"
                            )));
                        }
                        let idx: usize = text.parse().map_err(|_| {
                            damaged(format!(
                                "sheet {sheet_name:?}: invalid shared-string index {text:?}"
                            ))
                        })?;
                        if idx >= shared_count {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: shared-string index {idx} out of range"
                            )));
                        }
                    }
                    "n" => {
                        let n: f64 = text.parse().map_err(|_| {
                            damaged(format!("sheet {sheet_name:?}: invalid number {text:?}"))
                        })?;
                        if !n.is_finite() {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: non-finite number {text:?}"
                            )));
                        }
                    }
                    "str" | "e" => {
                        if text.is_empty() {
                            return Err(damaged(format!(
                                "sheet {sheet_name:?}: empty <v> for t={t:?}"
                            )));
                        }
                    }
                    _ => return Err(damaged(format!("unknown cell type {t:?}"))),
                }
            }
        }
    }
    Ok(())
}
