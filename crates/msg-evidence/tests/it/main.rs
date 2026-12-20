use cfb::CompoundFile;
use msg_evidence::{
    EntryKind, EvidenceError, Limits, MessageText, RecipientProperties, checked_stream_slice,
    decode_ptyp_string, inventory, message_text, recipient_properties, resolve_occurrence, verify,
};
use std::io::{Cursor, Write};

fn fixed_entry(tag: u32, value: [u8; 8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&tag.to_le_bytes());
    v.extend_from_slice(&6u32.to_le_bytes());
    v.extend_from_slice(&value);
    v
}
fn var_entry(tag: u32, size: u32) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&tag.to_le_bytes());
    v.extend_from_slice(&6u32.to_le_bytes());
    v.extend_from_slice(&size.to_le_bytes());
    v.extend_from_slice(&[0; 4]);
    v
}
fn put(comp: &mut CompoundFile<Cursor<Vec<u8>>>, path: &str, bytes: &[u8]) {
    comp.create_stream(path).unwrap().write_all(bytes).unwrap();
}

/// Synthetic .msg: root subject (001F) + fixed importance (0039/0003),
/// one recipient with a fixed entry, one attachment with 0102 data.
fn fixture() -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let subject: Vec<u8> = "Hi\u{0}"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut root_props = vec![0u8; 32];
    root_props.extend_from_slice(&var_entry(0x0037_001F, subject.len() as u32 + 2));
    let mut val = [0u8; 8];
    val[..4].copy_from_slice(&2u32.to_le_bytes());
    root_props.extend_from_slice(&fixed_entry(0x0039_0003, val));
    put(&mut comp, "/__properties_version1.0", &root_props);
    put(&mut comp, "/__substg1.0_0037001F", &subject);
    comp.create_storage("/__recip_version1.0_#00000000")
        .unwrap();
    let mut recip_props = vec![0u8; 8];
    let mut rval = [0u8; 8];
    rval[..4].copy_from_slice(&1u32.to_le_bytes());
    recip_props.extend_from_slice(&fixed_entry(0x0065_0003, rval));
    put(
        &mut comp,
        "/__recip_version1.0_#00000000/__properties_version1.0",
        &recip_props,
    );
    comp.create_storage("/__attach_version1.0_#00000000")
        .unwrap();
    let mut attach_props = vec![0u8; 8];
    attach_props.extend_from_slice(&var_entry(0x3701_0102, 3));
    put(
        &mut comp,
        "/__attach_version1.0_#00000000/__properties_version1.0",
        &attach_props,
    );
    put(
        &mut comp,
        "/__attach_version1.0_#00000000/__substg1.0_37010102",
        b"abc",
    );
    comp.into_inner().into_inner()
}

#[test]
fn inventory_and_verify_roundtrip() {
    let bytes = fixture();
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    assert_eq!(inv.input_len, bytes.len());
    assert_eq!(inv.file_sha256.len(), 64);
    // Walk order preserved; duplicates not collapsed: 4 occurrences.
    assert_eq!(inv.occurrences.len(), 4);
    let subj = inv
        .occurrences
        .iter()
        .find(|o| o.property_id == 0x0037)
        .unwrap();
    assert_eq!(subj.property_type, 0x001F);
    assert_eq!(subj.owner, "/");
    assert_eq!(subj.locator.stream_path, "/__substg1.0_0037001F");
    assert_eq!(subj.locator.offset, 0);
    assert_eq!(subj.declared_size, Some(8)); // Raw synthetic entry field.
    assert_eq!(subj.stream_len, Some(6));
    let fixed = inv
        .occurrences
        .iter()
        .find(|o| o.property_id == 0x0039)
        .unwrap();
    assert_eq!(fixed.locator.len, 8);
    assert_eq!(fixed.locator.offset, 32 + 16 + 8); // header + first entry + value field
    let recip = inv
        .occurrences
        .iter()
        .find(|o| o.owner.contains("__recip"))
        .unwrap();
    assert_eq!(recip.property_id, 0x0065);
    let attach = inv
        .occurrences
        .iter()
        .find(|o| o.property_id == 0x3701)
        .unwrap();
    assert_eq!(attach.locator.len, 3);
    assert!(
        inv.entries
            .iter()
            .any(|e| e.path == "/__attach_version1.0_#00000000" && e.kind == EntryKind::Storage)
    );
    let report = verify(&bytes, &inv, &Limits::default());
    assert!(report.hash_matches);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.occurrences_checked, 4);
}

#[test]
fn inventory_paths_use_canonical_slashes() {
    // Regression: on Windows `cfb` entry paths use backslashes, which broke
    // the slash-based owner/root/value-path logic below. Every reported
    // path, owner and locator must be slash-separated on any platform.
    let inv = inventory(&fixture(), &Limits::default()).unwrap();
    assert!(
        inv.entries
            .iter()
            .all(|e| e.path.starts_with('/') && !e.path.contains('\\'))
    );
    assert!(inv.entries.iter().any(|e| {
        e.path == "/__recip_version1.0_#00000000/__properties_version1.0"
            && e.kind == EntryKind::Stream
    }));
    assert!(inv.occurrences.iter().all(|o| {
        o.owner.starts_with('/')
            && !o.owner.contains('\\')
            && o.locator.stream_path.starts_with('/')
            && !o.locator.stream_path.contains('\\')
    }));
}

#[test]
fn verify_rejects_tampered_bytes() {
    let mut bytes = fixture();
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    bytes[100] ^= 0xFF; // any change breaks the whole-file hash
    let report = verify(&bytes, &inv, &Limits::default());
    assert!(!report.hash_matches);
    assert!(!report.failures.is_empty());
}

#[test]
fn bounds_checked_before_parsing() {
    let bytes = fixture();
    assert!(
        inventory(
            &bytes,
            &Limits {
                max_input_bytes: 10,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        inventory(
            &bytes,
            &Limits {
                max_entries: 1,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(inventory(b"not a compound file", &Limits::default()).is_err());
}

#[test]
fn non_multiple_property_stream_is_malformed() {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 33]);
    let bytes = comp.into_inner().into_inner();
    assert!(inventory(&bytes, &Limits::default()).is_err());
}

#[test]
fn verify_rejects_forged_metadata() {
    let bytes = fixture();
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.occurrences[0].declared_size = Some(9999);
    inv.occurrences[0].flags = 0xDEAD_BEEF;
    inv.occurrences[0].locator.len = 0;
    let report = verify(&bytes, &inv, &Limits::default());
    assert!(!report.failures.is_empty());
    let mut inv2 = inventory(&bytes, &Limits::default()).unwrap();
    inv2.entries.clear();
    assert!(
        !verify(&bytes, &inv2, &Limits::default())
            .failures
            .is_empty()
    );
}

#[test]
fn overflow_locators_and_unbounded_limits_rejected() {
    let bytes = fixture();
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    // Forged overflow locator: regeneration comparison rejects it, no panic.
    let mut forged = inv.clone();
    forged.occurrences[0].locator.offset = u64::MAX;
    forged.occurrences[0].locator.len = 2;
    assert!(
        !verify(&bytes, &forged, &Limits::default())
            .failures
            .is_empty()
    );
    // Zero-length / overflowing slice resolver.
    assert!(
        checked_stream_slice(
            &bytes,
            &inv.file_sha256,
            &Limits::default(),
            "/__substg1.0_0037001F",
            u64::MAX,
            2
        )
        .is_err()
    );
    assert!(
        checked_stream_slice(
            &bytes,
            &inv.file_sha256,
            &Limits::default(),
            "/__substg1.0_0037001F",
            0,
            0
        )
        .is_ok()
    );
    // Unreasonably large caller limits rejected everywhere.
    let huge = Limits {
        max_stream_bytes: usize::MAX,
        ..Default::default()
    };
    assert!(matches!(
        inventory(&bytes, &huge),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    assert!(
        checked_stream_slice(
            &bytes,
            &inv.file_sha256,
            &huge,
            "/__substg1.0_0037001F",
            0,
            1
        )
        .is_err()
    );
    assert!(!verify(&bytes, &inv, &huge).failures.is_empty());
    // Wrong hash binding.
    assert!(
        checked_stream_slice(
            &bytes,
            "00",
            &Limits::default(),
            "/__substg1.0_0037001F",
            0,
            1
        )
        .is_err()
    );
}

#[test]
fn boolean_is_fixed_and_multivalued_and_unknown_rejected() {
    // Boolean 0x0C1A/0x000B inline; multi-valued 0x101F rejected.
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    let mut v = [0u8; 8];
    v[0] = 1;
    props.extend_from_slice(&fixed_entry(0x0C1A_000B, v));
    put(&mut comp, "/__properties_version1.0", &props);
    let bytes = comp.into_inner().into_inner();
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    assert_eq!(inv.occurrences[0].property_type, 0x000B);
    assert_eq!(inv.occurrences[0].fixed_raw, Some(v));
    assert!(verify(&bytes, &inv, &Limits::default()).failures.is_empty());

    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    props.extend_from_slice(&var_entry(0x1037_101F, 1));
    put(&mut comp, "/__properties_version1.0", &props);
    put(&mut comp, "/__substg1.0_1037101F", b"x");
    let bytes = comp.into_inner().into_inner();
    assert!(inventory(&bytes, &Limits::default()).is_err());
}

#[test]
fn substring_owner_not_trusted() {
    // A storage merely *containing* the recipient marker is not a recipient:
    // header selection uses the immediate owner component only.
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0; 32]);
    comp.create_storage("/__recip_version1.0_#00000000")
        .unwrap();
    comp.create_storage("/__recip_version1.0_#00000000/child")
        .unwrap();
    let mut props = vec![0u8; 8];
    props.extend_from_slice(&fixed_entry(0x0065_0003, [0; 8]));
    put(
        &mut comp,
        "/__recip_version1.0_#00000000/child/__properties_version1.0",
        &props,
    );
    let bytes = comp.into_inner().into_inner();
    assert!(inventory(&bytes, &Limits::default()).is_err());
}

#[test]
fn malformed_cfb_rejected() {
    assert!(inventory(b"\xD0\xCF\x11\xE1 truncated", &Limits::default()).is_err());
    let empty = CompoundFile::create(Cursor::new(Vec::new()))
        .unwrap()
        .into_inner()
        .into_inner();
    assert!(inventory(&empty, &Limits::default()).is_err());
}

fn root_only(entries: Vec<Vec<u8>>) -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    for e in entries {
        props.extend_from_slice(&e);
    }
    put(&mut comp, "/__properties_version1.0", &props);
    comp.into_inner().into_inner()
}
#[test]
fn unproven_fixed_types_rejected_and_0040_accepted() {
    for t in [0x0009u16, 0x000D, 0x0010, 0x001D, 0x0000, 0x0001] {
        let bytes = root_only(vec![fixed_entry(0x8000_0000 | t as u32, [0; 8])]);
        assert!(inventory(&bytes, &Limits::default()).is_err(), "{t:04X}");
    }
    let bytes = root_only(vec![fixed_entry(0x8000_0040, [0; 8])]);
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    assert_eq!(inv.occurrences[0].property_type, 0x0040);
}
#[test]
fn stream_backed_requires_exact_listed_type() {
    for t in [0x0100u16, 0x0103, 0x101F, 0x0049] {
        let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        let mut props = vec![0u8; 32];
        props.extend_from_slice(&var_entry(0x8000_0000 | t as u32, 1));
        put(&mut comp, "/__properties_version1.0", &props);
        put(&mut comp, &format!("/__substg1.0_8000{:04X}", t), b"x");
        assert!(
            inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err(),
            "{t:04X}"
        );
    }
    // 0048 (PtypGuid) is stream-backed per MS-OXMSG 2.1.3.
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    props.extend_from_slice(&var_entry(0x8000_0048, 16));
    put(&mut comp, "/__properties_version1.0", &props);
    put(&mut comp, "/__substg1.0_80000048", &[0; 16]);
    let bytes = comp.into_inner().into_inner();
    assert_eq!(
        inventory(&bytes, &Limits::default()).unwrap().occurrences[0].stream_len,
        Some(16)
    );
}

#[test]
fn value_locator_must_refer_to_a_stream() {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    props.extend_from_slice(&var_entry(0x0037_001F, 2));
    put(&mut comp, "/__properties_version1.0", &props);
    comp.create_storage("/__substg1.0_0037001F").unwrap();
    assert!(inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err());
}
#[test]
fn declared_and_stream_sizes_exposed_without_assertion() {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    props.extend_from_slice(&var_entry(0x0037_001F, 999)); // deliberately mismatched raw declared size
    put(&mut comp, "/__properties_version1.0", &props);
    put(&mut comp, "/__substg1.0_0037001F", b"ab");
    let bytes = comp.into_inner().into_inner();
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    assert_eq!(inv.occurrences[0].declared_size, Some(999));
    assert_eq!(inv.occurrences[0].stream_len, Some(2));
}
#[test]
fn malformed_recip_suffix_rejected() {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0; 32]);
    comp.create_storage("/__recip_version1.0_#ZZZZZZZZ")
        .unwrap();
    let mut props = vec![0u8; 8];
    props.extend_from_slice(&fixed_entry(0x0065_0003, [0; 8]));
    put(
        &mut comp,
        "/__recip_version1.0_#ZZZZZZZZ/__properties_version1.0",
        &props,
    );
    assert!(inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err());
}

#[test]
fn duplicate_property_tag_per_owner_rejected() {
    let bytes = root_only(vec![
        fixed_entry(0x0039_0003, [0; 8]),
        fixed_entry(0x0039_0003, [1; 8]),
    ]);
    assert!(inventory(&bytes, &Limits::default()).is_err());
    let different_types = root_only(vec![
        fixed_entry(0x0039_0003, [0; 8]),
        fixed_entry(0x0039_0004, [1; 8]),
    ]);
    assert!(inventory(&different_types, &Limits::default()).is_err());
}
#[test]
fn referenced_streams_cumulative_and_per_stream_limits() {
    let bytes = fixture();
    assert!(
        inventory(
            &bytes,
            &Limits {
                max_referenced_bytes: 1,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        inventory(
            &bytes,
            &Limits {
                max_stream_bytes: 2,
                ..Default::default()
            }
        )
        .is_err()
    );
}
#[test]
fn resolve_occurrence_refuses_forged_inventory() {
    let bytes = fixture();
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    assert_eq!(
        resolve_occurrence(&bytes, &inv, 0, &Limits::default())
            .unwrap()
            .len(),
        6
    );
    inv.occurrences[0].locator.len = 999;
    assert!(resolve_occurrence(&bytes, &inv, 0, &Limits::default()).is_err());
    assert!(resolve_occurrence(&bytes, &inv, 99, &Limits::default()).is_err());
}
/// One root property stream with a single stream-backed occurrence.
fn string_fixture(stream: &[u8], declared: u32, typ: u16) -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    let tag = 0x0037_0000 | typ as u32;
    props.extend_from_slice(&var_entry(tag, declared));
    put(&mut comp, "/__properties_version1.0", &props);
    put(&mut comp, &format!("/__substg1.0_{tag:08X}"), stream);
    comp.into_inner().into_inner()
}
fn utf16le(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|u| u.to_le_bytes()).collect()
}
fn decode(bytes: &[u8]) -> Result<String, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("synthetic fixture should inventory");
    decode_ptyp_string(bytes, &inv, 0, &Limits::default())
}
#[test]
fn decode_ptyp_string_valid_non_ascii() {
    let text = "Héllo — \u{1F600} \u{4E2D}\u{6587}";
    let stream: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let bytes = string_fixture(&stream, stream.len() as u32 + 2, 0x001F);
    assert_eq!(decode(&bytes).unwrap(), text);
}
#[test]
fn decode_ptyp_string_rejects_malformed() {
    let good = utf16le(&['A' as u16, 0]);
    let cases: Vec<Vec<u8>> = vec![
        vec![],                                   // empty (declared = len+2)
        utf16le(&['A' as u16]),                   // missing final NUL
        utf16le(&['A' as u16, 0, 'B' as u16, 0]), // interior NUL
        utf16le(&[0]),                            // NUL-only
        vec![0x41, 0x00, 0x42],                   // odd length
        utf16le(&[0xD800, 0]),                    // lone high surrogate
        utf16le(&[0xDC00, 0]),                    // lone low surrogate
        good.clone(),
        good.clone(),
    ];
    for (i, stream) in cases.iter().enumerate() {
        let declared = stream.len() as u32 + 2;
        // The final two cases declare sizes above and below the required size.
        let declared = if i == 7 {
            declared + 2
        } else if i == 8 {
            declared - 2
        } else {
            declared
        };
        let bytes = string_fixture(stream, declared, 0x001F);
        assert!(decode(&bytes).is_err(), "malformed case {i} accepted");
    }
}
#[test]
fn decode_ptyp_string_rejects_wrong_type_and_forged_inventory() {
    let stream = utf16le(&['A' as u16, 0]);
    // PtypString8 (001E) with identical bytes is not PtypString.
    let bytes = string_fixture(&stream, stream.len() as u32 + 2, 0x001E);
    assert!(decode(&bytes).is_err());
    // Forged declared_size: resolve_occurrence refuses before decoding.
    let bytes = string_fixture(&stream, stream.len() as u32 + 2, 0x001F);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    assert!(decode_ptyp_string(&bytes, &inv, 99, &Limits::default()).is_err());
    let other = string_fixture(&utf16le(&['B' as u16, 0]), 6, 0x001F);
    assert!(decode_ptyp_string(&other, &inv, 0, &Limits::default()).is_err());
    inv.occurrences[0].declared_size = Some(9999);
    assert!(decode_ptyp_string(&bytes, &inv, 0, &Limits::default()).is_err());
}
#[test]
fn verify_size_checked_before_hashing() {
    let bytes = fixture();
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let r = verify(
        &bytes,
        &inv,
        &Limits {
            max_input_bytes: 10,
            ..Default::default()
        },
    );
    assert!(!r.hash_matches && r.occurrences_checked == 0 && !r.failures.is_empty());
}

fn utf16_stream(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}
struct Prop {
    pid: u16,
    typ: u16,
    stream: Vec<u8>,
}
fn prop(pid: u16, text: &str) -> Prop {
    Prop {
        pid,
        typ: 0x001F,
        stream: utf16_stream(text),
    }
}
/// Root props plus optional (storage path, props) children. Synthetic only.
fn build_text_fixture(root: Vec<Prop>, children: Vec<(&str, Vec<Prop>)>) -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    for p in &root {
        let tag = (p.pid as u32) << 16 | p.typ as u32;
        let extra = if p.typ == 0x001E { 1 } else { 2 };
        props.extend_from_slice(&var_entry(tag, p.stream.len() as u32 + extra));
    }
    put(&mut comp, "/__properties_version1.0", &props);
    for p in &root {
        let tag = (p.pid as u32) << 16 | p.typ as u32;
        put(&mut comp, &format!("/__substg1.0_{tag:08X}"), &p.stream);
    }
    for (storage, child_props) in &children {
        comp.create_storage(storage).unwrap();
        let mut cp = vec![0u8; 8];
        for p in child_props {
            let tag = (p.pid as u32) << 16 | p.typ as u32;
            let extra = if p.typ == 0x001E { 1 } else { 2 };
            cp.extend_from_slice(&var_entry(tag, p.stream.len() as u32 + extra));
        }
        put(
            &mut comp,
            &format!("{storage}/__properties_version1.0"),
            &cp,
        );
        for p in child_props {
            let tag = (p.pid as u32) << 16 | p.typ as u32;
            put(
                &mut comp,
                &format!("{storage}/__substg1.0_{tag:08X}"),
                &p.stream,
            );
        }
    }
    comp.into_inner().into_inner()
}
fn text_of(bytes: &[u8]) -> Result<MessageText, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("synthetic fixture should inventory");
    message_text(bytes, &inv, &Limits::default())
}
#[test]
fn message_text_subject_and_body_independent_non_ascii() {
    let bytes = build_text_fixture(
        vec![
            prop(0x0037, "Sujet — héllo"),
            prop(0x1000, "Body 中文 \u{1F600}"),
        ],
        vec![],
    );
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = message_text(&bytes, &inv, &Limits::default()).unwrap();
    assert_eq!(out.subject.as_ref().unwrap().value, "Sujet — héllo");
    assert_eq!(out.body.as_ref().unwrap().value, "Body 中文 \u{1F600}");
    let s = out.subject.as_ref().unwrap();
    let b = out.body.as_ref().unwrap();
    assert_ne!(s.occurrence_index, b.occurrence_index);
    // Citation consistency: indices point at root occurrences with matching IDs.
    assert_eq!(inv.occurrences[s.occurrence_index].property_id, 0x0037);
    assert_eq!(inv.occurrences[b.occurrence_index].property_id, 0x1000);
    assert!(
        inv.occurrences[s.occurrence_index].owner == "/"
            && inv.occurrences[b.occurrence_index].owner == "/"
    );
    assert!(
        inv.occurrences[s.occurrence_index].property_type == 0x001F
            && inv.occurrences[b.occurrence_index].property_type == 0x001F
    );
    // Body alone and subject alone.
    let only_body = text_of(&build_text_fixture(vec![prop(0x1000, "only body")], vec![])).unwrap();
    assert!(only_body.subject.is_none() && only_body.body.as_ref().unwrap().value == "only body");
    let only_subj = text_of(&build_text_fixture(
        vec![prop(0x0037, "only subject")],
        vec![],
    ))
    .unwrap();
    assert!(
        only_subj.body.is_none() && only_subj.subject.as_ref().unwrap().value == "only subject"
    );
    let with_other_body = text_of(&build_text_fixture(
        vec![
            prop(0x1000, "plain"),
            prop(0x1013, "<p>other representation</p>"),
        ],
        vec![],
    ))
    .unwrap();
    assert_eq!(with_other_body.body.unwrap().value, "plain");
}
#[test]
fn message_text_absent_and_non_root_same_ids_do_not_count() {
    let bytes = root_only(vec![fixed_entry(0x0039_0003, [0; 8])]);
    let out = text_of(&bytes).unwrap();
    assert_eq!(out, MessageText::default());
    let bytes = build_text_fixture(
        vec![],
        vec![
            (
                "/__recip_version1.0_#00000000",
                vec![prop(0x0037, "recip subject"), prop(0x1000, "recip body")],
            ),
            (
                "/__attach_version1.0_#00000000",
                vec![prop(0x0037, "attach subject"), prop(0x1000, "attach body")],
            ),
        ],
    );
    assert_eq!(text_of(&bytes).unwrap(), MessageText::default());
}
#[test]
fn message_text_unsupported_and_malformed_are_errors() {
    // String8 subject / body.
    let b = build_text_fixture(
        vec![Prop {
            pid: 0x0037,
            typ: 0x001E,
            stream: b"x\0".to_vec(),
        }],
        vec![],
    );
    assert!(text_of(&b).is_err());
    let b = build_text_fixture(
        vec![Prop {
            pid: 0x1000,
            typ: 0x001E,
            stream: b"x\0".to_vec(),
        }],
        vec![],
    );
    assert!(text_of(&b).is_err());
    // Malformed body: no final NUL.
    let b = build_text_fixture(
        vec![Prop {
            pid: 0x1000,
            typ: 0x001F,
            stream: utf16le(&['A' as u16]),
        }],
        vec![],
    );
    assert!(text_of(&b).is_err());
    // Malformed body: odd length.
    let b = build_text_fixture(
        vec![Prop {
            pid: 0x1000,
            typ: 0x001F,
            stream: vec![0x41, 0x00, 0x42],
        }],
        vec![],
    );
    assert!(text_of(&b).is_err());
}
#[test]
fn message_text_verifies_inventory_even_when_neither_field_exists() {
    let bytes = root_only(vec![fixed_entry(0x0039_0003, [0; 8])]);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.occurrences[0].flags = 0xDEAD_BEEF; // forged
    assert!(message_text(&bytes, &inv, &Limits::default()).is_err());
    // Stale: inventory from different bytes.
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let other = build_text_fixture(vec![prop(0x0037, "other")], vec![]);
    assert!(message_text(&other, &inv, &Limits::default()).is_err());
    // Present field + forged inventory also errors (no partial return).
    let bytes = build_text_fixture(vec![prop(0x0037, "s")], vec![]);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.occurrences[0].declared_size = Some(9999);
    assert!(message_text(&bytes, &inv, &Limits::default()).is_err());
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let limits = Limits {
        max_input_bytes: 1,
        ..Limits::default()
    };
    assert!(matches!(
        message_text(&bytes, &inv, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
}

// --- recipient_properties ---
struct RE {
    pid: u16,
    typ: u16,
    fixed: Option<[u8; 8]>,
    stream: Option<Vec<u8>>,
}
fn re_int(pid: u16, v: u32) -> RE {
    let mut f = [0u8; 8];
    f[..4].copy_from_slice(&v.to_le_bytes());
    RE {
        pid,
        typ: 0x0003,
        fixed: Some(f),
        stream: None,
    }
}
fn re_str(pid: u16, text: &str) -> RE {
    RE {
        pid,
        typ: 0x001F,
        fixed: None,
        stream: Some(utf16_stream(text)),
    }
}
fn re_raw(pid: u16, typ: u16, stream: Vec<u8>) -> RE {
    RE {
        pid,
        typ,
        fixed: None,
        stream: Some(stream),
    }
}
/// Root empty + given storages (recip/attach/root handled by caller via path).
fn build_storages(children: Vec<(&str, Vec<RE>)>) -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    for (storage, props) in &children {
        comp.create_storage(storage).unwrap();
        let mut cp = vec![0u8; 8];
        for p in props {
            let tag = (p.pid as u32) << 16 | p.typ as u32;
            match (&p.fixed, &p.stream) {
                (Some(f), _) => cp.extend_from_slice(&fixed_entry(tag, *f)),
                (_, Some(s)) => cp.extend_from_slice(&var_entry(
                    tag,
                    s.len() as u32 + if p.typ == 0x001E { 1 } else { 2 },
                )),
                _ => panic!("entry needs value"),
            }
        }
        put(
            &mut comp,
            &format!("{storage}/__properties_version1.0"),
            &cp,
        );
        for p in props {
            if let Some(s) = &p.stream {
                let tag = (p.pid as u32) << 16 | p.typ as u32;
                put(&mut comp, &format!("{storage}/__substg1.0_{tag:08X}"), s);
            }
        }
    }
    comp.into_inner().into_inner()
}
fn recips(bytes: &[u8]) -> Result<Vec<RecipientProperties>, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("inventory should succeed");
    recipient_properties(bytes, &inv, &Limits::default())
}
fn recips_forged(bytes: &[u8]) -> bool {
    let mut inv = inventory(bytes, &Limits::default()).unwrap();
    if let Some(o) = inv.occurrences.first_mut() {
        o.flags = 0xDEAD_BEEF;
    }
    matches!(recipient_properties(bytes, &inv, &Limits::default()), Err(EvidenceError::Malformed(message)) if message == "supplied inventory does not regenerate from input")
}
#[test]
fn recipients_two_distinct_duplicate_display_roles_and_missing() {
    let bytes = build_storages(vec![
        (
            "/__recip_version1.0_#00000000",
            vec![
                re_int(0x0C15, 1),
                re_str(0x3001, "Same"),
                re_str(0x3002, "SMTP"),
                re_str(0x3003, "a@example.test"),
                re_str(0x39FE, "a@example.test"),
            ],
        ),
        (
            "/__recip_version1.0_#00000001",
            vec![
                re_int(0x0C15, 2),
                re_str(0x3001, "Same"),
                re_str(0x3002, "EX"),
                re_str(0x3003, "b"),
            ],
        ), // no smtp
        (
            "/__recip_version1.0_#00000002",
            vec![re_int(0x0C15, 3), re_str(0x3001, "C")],
        ),
        (
            "/__recip_version1.0_#00000003",
            vec![re_int(0x0C15, 99), re_str(0x3001, "Unknown")],
        ),
        (
            "/__recip_version1.0_#00000004",
            vec![re_str(0x3001, "NoRole")],
        ), // missing role
        ("/__recip_version1.0_#00000005", vec![]), // zero occurrences
    ]);
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = recipient_properties(&bytes, &inv, &Limits::default()).unwrap();
    assert_eq!(out.len(), 6);
    assert_eq!(out[0].recipient_type.as_ref().unwrap().value, 1);
    assert_eq!(out[1].recipient_type.as_ref().unwrap().value, 2);
    assert_eq!(out[2].recipient_type.as_ref().unwrap().value, 3);
    assert_eq!(out[3].recipient_type.as_ref().unwrap().value, 99); // raw retained
    assert!(out[4].recipient_type.is_none());
    assert_eq!(out[0].display_name.as_ref().unwrap().value, "Same");
    assert_eq!(out[1].display_name.as_ref().unwrap().value, "Same");
    assert_ne!(
        out[0].display_name.as_ref().unwrap().occurrence_index,
        out[1].display_name.as_ref().unwrap().occurrence_index
    );
    assert_eq!(
        out[0].smtp_address.as_ref().unwrap().value,
        "a@example.test"
    );
    assert!(out[1].smtp_address.is_none());
    assert_eq!(out[1].email_address.as_ref().unwrap().value, "b");
    assert_eq!(
        out[5],
        RecipientProperties {
            storage_path: "/__recip_version1.0_#00000005".into(),
            ..Default::default()
        }
    );
    // occurrence indices point at matching owners/ids
    for r in &out {
        if let Some(role) = &r.recipient_type {
            let occurrence = &inv.occurrences[role.occurrence_index];
            assert_eq!(occurrence.owner, r.storage_path);
            assert_eq!(occurrence.property_id, 0x0C15);
            let bytes = resolve_occurrence(&bytes, &inv, role.occurrence_index, &Limits::default())
                .unwrap();
            assert_eq!(
                u32::from_le_bytes(bytes[..4].try_into().unwrap()),
                role.value
            );
        }
        for (property_id, field) in [
            (0x3001, &r.display_name),
            (0x3002, &r.address_type),
            (0x3003, &r.email_address),
            (0x39FE, &r.smtp_address),
        ] {
            if let Some(field) = field {
                assert_eq!(
                    inv.occurrences[field.occurrence_index].owner,
                    r.storage_path
                );
                assert_eq!(
                    inv.occurrences[field.occurrence_index].property_id,
                    property_id
                );
                assert_eq!(
                    decode_ptyp_string(&bytes, &inv, field.occurrence_index, &Limits::default())
                        .unwrap(),
                    field.value
                );
            }
        }
    }
}
#[test]
fn recipients_ignore_root_and_attachment_same_ids() {
    let root = root_only(vec![fixed_entry(0x0C15_0003, [1, 0, 0, 0, 0, 0, 0, 0])]);
    assert!(recips(&root).unwrap().is_empty());
    let bytes = build_storages(vec![
        (
            "/__attach_version1.0_#00000000",
            vec![re_int(0x0C15, 1), re_str(0x3001, "Attach")],
        ),
        (
            "/__recip_version1.0_#00000000",
            vec![re_str(0x3001, "Real")],
        ),
    ]);
    let out = recips(&bytes).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].display_name.as_ref().unwrap().value, "Real");
}
#[test]
fn recipients_wrong_type_and_string8_are_errors_but_inventory_ok() {
    for child in [
        vec![RE {
            pid: 0x0C15,
            typ: 0x0004,
            fixed: Some([0; 8]),
            stream: None,
        }],
        vec![RE {
            pid: 0x0C15,
            typ: 0x001F,
            fixed: None,
            stream: Some(utf16_stream("1")),
        }],
        vec![re_raw(0x3001, 0x001E, b"x\0".to_vec())],
        vec![RE {
            pid: 0x3001,
            typ: 0x0003,
            fixed: Some([0; 8]),
            stream: None,
        }],
        vec![re_raw(0x39FE, 0x001F, vec![0x41, 0x00])],
    ] {
        let bytes = build_storages(vec![("/__recip_version1.0_#00000000", child)]);
        assert!(
            inventory(&bytes, &Limits::default()).is_ok(),
            "inventory should succeed for wrong-type case"
        );
        assert!(recips(&bytes).is_err());
    }
}
#[test]
fn recipients_missing_prop_stream_and_malformed_name_error() {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    comp.create_storage("/__recip_version1.0_#00000000")
        .unwrap();
    let bytes = comp.into_inner().into_inner();
    assert!(inventory(&bytes, &Limits::default()).is_err());
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    comp.create_storage("/__recip_version1.0_bad").unwrap();
    let bytes = comp.into_inner().into_inner();
    assert!(inventory(&bytes, &Limits::default()).is_err());
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    comp.create_storage("/__RECIP_version1.0_#00000000")
        .unwrap();
    put(
        &mut comp,
        "/__RECIP_version1.0_#00000000/__properties_version1.0",
        &[0u8; 8],
    );
    assert!(inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err());
}
#[test]
fn recipients_verify_even_when_no_recipients() {
    let bytes = root_only(vec![fixed_entry(0x0039_0003, [0; 8])]);
    assert_eq!(recips(&bytes).unwrap(), Vec::<RecipientProperties>::new());
    assert!(recips_forged(&bytes));
    // stale inventory
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let other = build_storages(vec![(
        "/__recip_version1.0_#00000000",
        vec![re_str(0x3001, "x")],
    )]);
    assert!(recipient_properties(&other, &inv, &Limits::default()).is_err());
}
#[test]
fn recipients_forged_inventory_errors() {
    let bytes = build_storages(vec![(
        "/__recip_version1.0_#00000000",
        vec![re_str(0x3001, "x")],
    )]);
    assert!(recips_forged(&bytes));
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    for change in 0..3 {
        let mut forged = inv.clone();
        let loc = &mut forged.occurrences[0].locator;
        match change {
            0 => loc.offset += 1,
            1 => loc.len += 1,
            _ => loc.stream_path.push_str("_other"),
        }
        assert!(
            matches!(recipient_properties(&bytes, &forged, &Limits::default()), Err(EvidenceError::Malformed(message)) if message == "supplied inventory does not regenerate from input")
        );
    }
}

// --- message_times ---
use msg_evidence::{MessageTimes, message_times};
fn time_entry(pid: u16, ticks: u64) -> Vec<u8> {
    fixed_entry((pid as u32) << 16 | 0x0040, ticks.to_le_bytes())
}
fn times_of(bytes: &[u8]) -> Result<MessageTimes, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("inventory should succeed");
    message_times(bytes, &inv, &Limits::default())
}
fn build_time_fixture(root: Vec<Vec<u8>>, child: Option<Vec<Vec<u8>>>) -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut props = vec![0u8; 32];
    for e in &root {
        props.extend_from_slice(e);
    }
    put(&mut comp, "/__properties_version1.0", &props);
    if let Some(child) = child {
        comp.create_storage("/__recip_version1.0_#00000000")
            .unwrap();
        let mut cp = vec![0u8; 8];
        for e in &child {
            cp.extend_from_slice(e);
        }
        put(
            &mut comp,
            "/__recip_version1.0_#00000000/__properties_version1.0",
            &cp,
        );
    }
    comp.into_inner().into_inner()
}
#[test]
fn message_times_distinct_equal_and_extremes_raw() {
    let bytes = build_time_fixture(
        vec![
            time_entry(0x0039, 1_234_567_890),
            time_entry(0x0E06, 9_876_543_210),
        ],
        None,
    );
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = message_times(&bytes, &inv, &Limits::default()).unwrap();
    assert_eq!(out.submission.as_ref().unwrap().ticks, 1_234_567_890);
    assert_eq!(out.delivery.as_ref().unwrap().ticks, 9_876_543_210);
    assert_ne!(
        out.submission.as_ref().unwrap().occurrence_index,
        out.delivery.as_ref().unwrap().occurrence_index
    );
    for (id, field) in [(0x0039, &out.submission), (0x0E06, &out.delivery)] {
        let field = field.as_ref().unwrap();
        let o = &inv.occurrences[field.occurrence_index];
        assert_eq!(
            (o.owner.as_str(), o.property_id, o.property_type),
            ("/", id, 0x0040)
        );
        let bytes =
            resolve_occurrence(&bytes, &inv, field.occurrence_index, &Limits::default()).unwrap();
        assert_eq!(u64::from_le_bytes(bytes.try_into().unwrap()), field.ticks);
    }
    // Equal values remain distinct occurrences.
    let out = times_of(&build_time_fixture(
        vec![time_entry(0x0039, 42), time_entry(0x0E06, 42)],
        None,
    ))
    .unwrap();
    assert_eq!(out.submission.as_ref().unwrap().ticks, 42);
    assert_eq!(out.delivery.as_ref().unwrap().ticks, 42);
    assert_ne!(
        out.submission.as_ref().unwrap().occurrence_index,
        out.delivery.as_ref().unwrap().occurrence_index
    );
    // 0 and u64::MAX preserved raw, no sentinel interpretation.
    let out = times_of(&build_time_fixture(
        vec![time_entry(0x0039, 0), time_entry(0x0E06, u64::MAX)],
        None,
    ))
    .unwrap();
    assert_eq!(out.submission.as_ref().unwrap().ticks, 0);
    assert_eq!(out.delivery.as_ref().unwrap().ticks, u64::MAX);
    // Independently absent.
    let out = times_of(&build_time_fixture(vec![time_entry(0x0E06, 7)], None)).unwrap();
    assert!(out.submission.is_none() && out.delivery.as_ref().unwrap().ticks == 7);
}
#[test]
fn message_times_missing_and_child_only_ignored() {
    assert_eq!(
        times_of(&build_time_fixture(vec![], None)).unwrap(),
        MessageTimes::default()
    );
    // Child occurrences (even wrong-type) ignored; root-only result.
    let out = times_of(&build_time_fixture(
        vec![time_entry(0x0039, 5)],
        Some(vec![
            fixed_entry(0x0039_0003, [0; 8]),
            time_entry(0x0E06, 999),
        ]),
    ))
    .unwrap();
    assert_eq!(out.submission.as_ref().unwrap().ticks, 5);
    assert!(out.delivery.is_none());
    assert_eq!(
        times_of(&build_time_fixture(
            vec![],
            Some(vec![time_entry(0x0039, 1), time_entry(0x0E06, 2)])
        ))
        .unwrap(),
        MessageTimes::default()
    );
    let attachment = build_storages(vec![(
        "/__attach_version1.0_#00000000",
        vec![RE {
            pid: 0x0039,
            typ: 0x0040,
            fixed: Some(3u64.to_le_bytes()),
            stream: None,
        }],
    )]);
    assert_eq!(times_of(&attachment).unwrap(), MessageTimes::default());
}
#[test]
fn message_times_wrong_type_error_but_inventory_ok() {
    for bad in [
        fixed_entry(0x0039_0003, [0; 8]),
        fixed_entry(0x0039_0005, [0; 8]),
        fixed_entry(0x0E06_0006, [0; 8]),
        fixed_entry(0x0E06_000B, [0; 8]),
    ] {
        let bytes = build_time_fixture(vec![bad], None);
        assert!(inventory(&bytes, &Limits::default()).is_ok());
        assert!(times_of(&bytes).is_err());
    }
    let stream_backed = build_text_fixture(vec![prop(0x0039, "not a time")], vec![]);
    assert!(inventory(&stream_backed, &Limits::default()).is_ok());
    assert!(times_of(&stream_backed).is_err());
    // One good + one wrong type: error, no partial success.
    let bytes = build_time_fixture(
        vec![time_entry(0x0039, 1), fixed_entry(0x0E06_0003, [0; 8])],
        None,
    );
    assert!(times_of(&bytes).is_err());
}
#[test]
fn message_times_forged_stale_locator_and_limits() {
    let bytes = build_time_fixture(vec![time_entry(0x0039, 11), time_entry(0x0E06, 22)], None);
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    for change in 0..4 {
        let mut forged = inv.clone();
        match change {
            0 => forged.occurrences[0].flags = 0xDEAD_BEEF,
            1 => forged.occurrences[0].locator.offset += 1,
            2 => forged.occurrences[0].locator.len += 1,
            _ => forged.occurrences[0].locator.stream_path.push_str("_x"),
        }
        assert!(message_times(&bytes, &forged, &Limits::default()).is_err());
    }
    let other = build_time_fixture(vec![time_entry(0x0039, 99)], None);
    assert!(message_times(&other, &inv, &Limits::default()).is_err());
    let limits = Limits {
        max_input_bytes: 1,
        ..Limits::default()
    };
    assert!(matches!(
        message_times(&bytes, &inv, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    // Empty result still verifies whole inventory.
    let bytes = build_time_fixture(vec![], None);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.entries.clear();
    assert!(message_times(&bytes, &inv, &Limits::default()).is_err());
    assert_eq!(times_of(&bytes).unwrap(), MessageTimes::default());
}

// --- filetime_to_utc / message_times_utc ---
use msg_evidence::{FileTimeError, RawFileTime, filetime_to_utc, message_times_utc};
const EPOCH_TICKS: u64 = 116_444_736_000_000_000; // 1970-01-01T00:00:00Z
#[test]
fn filetime_to_utc_epoch_both_sides_and_subsecond() {
    let at = |ticks: u64, idx: usize| {
        filetime_to_utc(&RawFileTime {
            ticks,
            occurrence_index: idx,
        })
        .unwrap()
    };
    assert_eq!(at(EPOCH_TICKS, 3).utc.timestamp(), 0);
    assert_eq!(at(EPOCH_TICKS, 3).utc.timestamp_subsec_nanos(), 0);
    assert_eq!(at(EPOCH_TICKS, 3).occurrence_index, 3);
    assert_eq!(at(EPOCH_TICKS - 10_000_000, 0).utc.timestamp(), -1); // 1969-12-31T23:59:59Z
    assert_eq!(at(EPOCH_TICKS - 1, 0).utc.timestamp(), -1);
    assert_eq!(
        at(EPOCH_TICKS - 1, 0).utc.timestamp_subsec_nanos(),
        999_999_900
    );
    assert_eq!(at(EPOCH_TICKS + 1, 1).utc.timestamp_subsec_nanos(), 100); // exact 100ns
    assert_eq!(
        at(EPOCH_TICKS + 9_999_999, 2).utc.timestamp_subsec_nanos(),
        999_999_900
    );
    assert_eq!(at(EPOCH_TICKS + 10_000_000, 4).utc.timestamp(), 1);
}
#[test]
fn filetime_to_utc_sentinels_and_out_of_range() {
    assert_eq!(
        filetime_to_utc(&RawFileTime {
            ticks: 0,
            occurrence_index: 0
        }),
        Err(FileTimeError::Zero {
            occurrence_index: 0
        })
    );
    assert_eq!(
        filetime_to_utc(&RawFileTime {
            ticks: u64::MAX,
            occurrence_index: 0
        }),
        Err(FileTimeError::Max {
            occurrence_index: 0
        })
    );
    // u64::MAX-1 is representable in chrono: assert Ok, not OutOfRange.
    let near_max = filetime_to_utc(&RawFileTime {
        ticks: u64::MAX - 1,
        occurrence_index: 7,
    })
    .unwrap();
    assert_eq!(near_max.occurrence_index, 7);
    assert!(near_max.utc.timestamp() > 0);
    // No other u64 tick is OutOfRange: max u64 ticks map to ~1.84e12s,
    // below chrono's maximum timestamp, so OutOfRange is defensive only.
    assert_eq!(
        filetime_to_utc(&RawFileTime {
            ticks: 1,
            occurrence_index: 0
        })
        .unwrap()
        .utc
        .timestamp(),
        -11_644_473_600
    );
}
#[test]
fn message_times_utc_preserves_sources_indices_and_absence() {
    let bytes = build_time_fixture(
        vec![
            time_entry(0x0039, EPOCH_TICKS - 10_000_000),
            time_entry(0x0E06, EPOCH_TICKS + 1),
        ],
        None,
    );
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = message_times_utc(&bytes, &inv, &Limits::default()).unwrap();
    let sub = out.submission.as_ref().unwrap().as_ref().unwrap();
    let del = out.delivery.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(sub.utc.timestamp(), -1);
    assert_eq!(del.utc.timestamp_subsec_nanos(), 100);
    assert_ne!(sub.occurrence_index, del.occurrence_index);
    // Absence is None; present is Some(Ok).
    let bytes = build_time_fixture(vec![time_entry(0x0E06, EPOCH_TICKS)], None);
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = message_times_utc(&bytes, &inv, &Limits::default()).unwrap();
    assert!(out.submission.is_none());
    assert!(matches!(out.delivery, Some(Ok(_))));
    // One sentinel does not hide the other field; raw extractor unchanged.
    let bytes = build_time_fixture(
        vec![time_entry(0x0E06, EPOCH_TICKS), time_entry(0x0039, 0)],
        None,
    );
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = message_times_utc(&bytes, &inv, &Limits::default()).unwrap();
    let source_index = message_times(&bytes, &inv, &Limits::default())
        .unwrap()
        .submission
        .unwrap()
        .occurrence_index;
    assert!(source_index > 0);
    assert_eq!(
        out.submission,
        Some(Err(FileTimeError::Zero {
            occurrence_index: source_index
        }))
    );
    assert_eq!(
        out.delivery
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .utc
            .timestamp(),
        0
    );
    assert_eq!(
        message_times(&bytes, &inv, &Limits::default())
            .unwrap()
            .submission
            .unwrap()
            .ticks,
        0
    );
    // Forged inventory remains an EvidenceError, not a per-field error.
    let mut forged = inv.clone();
    forged.occurrences[0].locator.offset += 1;
    assert!(matches!(
        message_times_utc(&bytes, &forged, &Limits::default()),
        Err(EvidenceError::Malformed(_))
    ));
}

// --- sender_properties ---
use msg_evidence::{SenderProperties, sender_properties};
fn senders(bytes: &[u8]) -> Result<SenderProperties, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("inventory should succeed");
    sender_properties(bytes, &inv, &Limits::default())
}
#[test]
fn sender_distinct_and_identical_groups() {
    let mk = |id: u16, t: &str| prop(id, t);
    let bytes = build_text_fixture(
        vec![
            mk(0x0C1A, "Sender A"),
            mk(0x0C1E, "SMTP"),
            mk(0x0C1F, "a@example.test"),
            mk(0x5D01, "a@example.test"),
            mk(0x0042, "Repr B"),
            mk(0x0064, "EX"),
            mk(0x0065, "b"),
            mk(0x5D02, "b@example.test"),
        ],
        vec![],
    );
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = sender_properties(&bytes, &inv, &Limits::default()).unwrap();
    assert_eq!(out.sender.name.as_ref().unwrap().value, "Sender A");
    assert_eq!(out.sent_representing.name.as_ref().unwrap().value, "Repr B");
    assert_eq!(out.sender.address_type.as_ref().unwrap().value, "SMTP");
    assert_eq!(
        out.sent_representing.address_type.as_ref().unwrap().value,
        "EX"
    );
    assert_eq!(
        out.sender.smtp_address.as_ref().unwrap().value,
        "a@example.test"
    );
    assert_eq!(
        out.sent_representing.smtp_address.as_ref().unwrap().value,
        "b@example.test"
    );
    assert_eq!(
        out.sender.email_address.as_ref().unwrap().value,
        "a@example.test"
    );
    assert_eq!(
        out.sent_representing.email_address.as_ref().unwrap().value,
        "b"
    );
    // indices distinct and consistent with ids/owner/type
    let mut seen = std::collections::HashSet::new();
    for (f, id) in [
        (&out.sender.name, 0x0C1A),
        (&out.sender.address_type, 0x0C1E),
        (&out.sender.email_address, 0x0C1F),
        (&out.sender.smtp_address, 0x5D01),
        (&out.sent_representing.name, 0x0042),
        (&out.sent_representing.address_type, 0x0064),
        (&out.sent_representing.email_address, 0x0065),
        (&out.sent_representing.smtp_address, 0x5D02),
    ] {
        let f = f.as_ref().unwrap();
        assert!(seen.insert(f.occurrence_index));
        let o = &inv.occurrences[f.occurrence_index];
        assert_eq!(
            (o.owner.as_str(), o.property_id, o.property_type),
            ("/", id, 0x001F)
        );
        assert_eq!(
            decode_ptyp_string(&bytes, &inv, f.occurrence_index, &Limits::default()).unwrap(),
            f.value
        );
    }
    // Identical values in both groups remain distinct occurrences.
    let bytes = build_text_fixture(
        vec![
            prop(0x0C1A, "Same"),
            prop(0x0042, "Same"),
            prop(0x0C1F, "x"),
            prop(0x0065, "x"),
        ],
        vec![],
    );
    let out = senders(&bytes).unwrap();
    assert_eq!(out.sender.name.as_ref().unwrap().value, "Same");
    assert_eq!(out.sent_representing.name.as_ref().unwrap().value, "Same");
    assert_ne!(
        out.sender.name.as_ref().unwrap().occurrence_index,
        out.sent_representing
            .name
            .as_ref()
            .unwrap()
            .occurrence_index
    );
}
#[test]
fn sender_independently_absent_and_child_only_ignored() {
    let out = senders(&build_text_fixture(
        vec![prop(0x0C1A, "OnlySender")],
        vec![],
    ))
    .unwrap();
    assert!(
        out.sender.name.is_some()
            && out.sender.smtp_address.is_none()
            && out.sent_representing.name.is_none()
    );
    let out = senders(&build_text_fixture(
        vec![],
        vec![
            (
                "/__recip_version1.0_#00000000",
                vec![prop(0x0C1A, "Child"), prop(0x0042, "Child")],
            ),
            (
                "/__attach_version1.0_#00000000",
                vec![prop(0x5D01, "Child"), prop(0x5D02, "Child")],
            ),
        ],
    ))
    .unwrap();
    assert_eq!(out, SenderProperties::default());
    // Empty groups still succeed on valid empty root.
    assert_eq!(
        senders(&build_text_fixture(vec![], vec![])).unwrap(),
        SenderProperties::default()
    );
}
#[test]
fn sender_wrong_type_string8_and_malformed_are_errors() {
    for bad in [
        vec![Prop {
            pid: 0x0C1A,
            typ: 0x001E,
            stream: b"x\0".to_vec(),
        }],
        vec![Prop {
            pid: 0x5D02,
            typ: 0x001E,
            stream: b"x\0".to_vec(),
        }],
        vec![Prop {
            pid: 0x0065,
            typ: 0x0102,
            stream: b"x".to_vec(),
        }],
        vec![Prop {
            pid: 0x0C1F,
            typ: 0x001F,
            stream: utf16le(&['A' as u16]),
        }],
        vec![Prop {
            pid: 0x0042,
            typ: 0x001F,
            stream: vec![0x41, 0x00, 0x42],
        }],
        vec![Prop {
            pid: 0x5D01,
            typ: 0x001F,
            stream: utf16le(&[0xD800, 0]),
        }],
    ] {
        let bytes = build_text_fixture(bad, vec![]);
        assert!(inventory(&bytes, &Limits::default()).is_ok());
        assert!(senders(&bytes).is_err());
    }
}
#[test]
fn sender_forged_stale_and_locator_tampering_no_partial_success() {
    let bytes = build_text_fixture(vec![prop(0x0C1A, "S"), prop(0x0042, "R")], vec![]);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.occurrences[0].flags = 0xDEAD_BEEF;
    assert!(sender_properties(&bytes, &inv, &Limits::default()).is_err());
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let other = build_text_fixture(vec![prop(0x0C1A, "Other")], vec![]);
    assert!(sender_properties(&other, &inv, &Limits::default()).is_err());
    let limits = Limits {
        max_input_bytes: 1,
        ..Limits::default()
    };
    assert!(matches!(
        sender_properties(&bytes, &inv, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    for change in 0..3 {
        let mut forged = inv.clone();
        let loc = &mut forged.occurrences[0].locator;
        match change {
            0 => loc.offset += 1,
            1 => loc.len += 1,
            _ => loc.stream_path.push_str("_x"),
        }
        assert!(sender_properties(&bytes, &forged, &Limits::default()).is_err());
    }
    // Empty-group forged inventory still errors (whole-inventory verification).
    let bytes = root_only(vec![fixed_entry(0x0039_0003, [0; 8])]);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.occurrences[0].flags = 0xDEAD_BEEF;
    assert!(sender_properties(&bytes, &inv, &Limits::default()).is_err());
    // No partial success: one good + one malformed => error, not a partial struct.
    let bytes = build_text_fixture(
        vec![
            prop(0x0C1A, "Good"),
            Prop {
                pid: 0x0042,
                typ: 0x001F,
                stream: utf16le(&['A' as u16]),
            },
        ],
        vec![],
    );
    assert!(senders(&bytes).is_err());
}

// --- attachment_properties / resolve_by_value_attachment ---
use msg_evidence::{
    AttachmentBatchStatus, AttachmentProperties, AttachmentResolution, attachment_properties,
    resolve_by_value_attachment, resolve_by_value_attachments,
};
fn att_int(pid: u16, v: u32) -> Vec<u8> {
    let mut f = [0u8; 8];
    f[..4].copy_from_slice(&v.to_le_bytes());
    fixed_entry((pid as u32) << 16 | 0x0003, f)
}
fn att_str(pid: u16, text: &str) -> (Vec<u8>, Vec<u8>) {
    let s = utf16_stream(text);
    (
        var_entry((pid as u32) << 16 | 0x001F, s.len() as u32 + 2),
        s,
    )
}
fn att_bin(pid: u16, data: &[u8], declared: Option<u32>) -> (Vec<u8>, Vec<u8>) {
    (
        var_entry(
            (pid as u32) << 16 | 0x0102,
            declared.unwrap_or(data.len() as u32),
        ),
        data.to_vec(),
    )
}
// One storage: entries are (entry_bytes, optional stream bytes). Stream path derived from tag.
type AttachProps = Vec<(Vec<u8>, Option<Vec<u8>>)>;
fn build_attach(children: Vec<(&str, AttachProps)>) -> Vec<u8> {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    for (storage, props) in &children {
        comp.create_storage(storage).unwrap();
        let mut cp = vec![0u8; 8];
        for (e, _) in props {
            cp.extend_from_slice(e);
        }
        put(
            &mut comp,
            &format!("{storage}/__properties_version1.0"),
            &cp,
        );
        for (e, stream) in props {
            if let Some(s) = stream {
                let tag = u32::from_le_bytes(e[..4].try_into().unwrap());
                put(&mut comp, &format!("{storage}/__substg1.0_{tag:08X}"), s);
            }
        }
    }
    comp.into_inner().into_inner()
}
fn att_entry(e: Vec<u8>) -> (Vec<u8>, Option<Vec<u8>>) {
    (e, None)
}
fn att_stream(e: Vec<u8>, s: Vec<u8>) -> (Vec<u8>, Option<Vec<u8>>) {
    (e, Some(s))
}
fn atts(bytes: &[u8]) -> Result<Vec<AttachmentProperties>, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("inventory should succeed");
    attachment_properties(bytes, &inv, &Limits::default())
}
fn resolve(bytes: &[u8], path: &str) -> Result<Vec<u8>, EvidenceError> {
    let inv = inventory(bytes, &Limits::default()).expect("inventory should succeed");
    resolve_by_value_attachment(bytes, &inv, path, &Limits::default())
}
const A0: &str = "/__attach_version1.0_#00000000";
const A1: &str = "/__attach_version1.0_#00000001";
#[test]
fn attachments_duplicates_zero_and_method1_bytes() {
    let (f0, s0) = att_str(0x3704, "same.txt");
    let (l0, ls0) = att_str(0x3707, "same long.txt");
    let (m0, ms0) = att_str(0x370E, "text/plain");
    let (d0, ds0) = att_bin(0x3701, b"hello", None);
    let (f1, s1) = att_str(0x3704, "same.txt");
    let (d1, ds1) = att_bin(0x3701, b"hello", None);
    let bytes = build_attach(vec![
        (
            A0,
            vec![
                att_entry(att_int(0x3705, 1)),
                att_stream(f0, s0),
                att_stream(l0, ls0),
                att_stream(m0, ms0),
                att_stream(d0, ds0),
            ],
        ),
        (
            A1,
            vec![
                att_entry(att_int(0x3705, 1)),
                att_stream(f1, s1),
                att_stream(d1, ds1),
            ],
        ),
        ("/__attach_version1.0_#00000002", vec![]),
    ]);
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let out = attachment_properties(&bytes, &inv, &Limits::default()).unwrap();
    assert_eq!(out.len(), 3);
    assert_eq!(out[0].method.as_ref().unwrap().value, 1);
    assert_eq!(out[0].filename.as_ref().unwrap().value, "same.txt");
    assert_eq!(
        out[0].long_filename.as_ref().unwrap().value,
        "same long.txt"
    );
    assert_eq!(out[0].mime_tag.as_ref().unwrap().value, "text/plain");
    assert_ne!(
        out[0].filename.as_ref().unwrap().occurrence_index,
        out[1].filename.as_ref().unwrap().occurrence_index
    );
    assert_ne!(out[0].data_occurrence_index, out[1].data_occurrence_index);
    for attachment in &out {
        for (id, field) in [
            (0x3704, &attachment.filename),
            (0x3707, &attachment.long_filename),
            (0x370E, &attachment.mime_tag),
        ] {
            if let Some(field) = field {
                let occurrence = &inv.occurrences[field.occurrence_index];
                assert_eq!(
                    (occurrence.owner.as_str(), occurrence.property_id),
                    (attachment.storage_path.as_str(), id)
                );
                assert_eq!(
                    decode_ptyp_string(&bytes, &inv, field.occurrence_index, &Limits::default())
                        .unwrap(),
                    field.value
                );
            }
        }
        if let Some(index) = attachment.data_occurrence_index {
            let occurrence = &inv.occurrences[index];
            assert_eq!(
                (occurrence.owner.as_str(), occurrence.property_id),
                (attachment.storage_path.as_str(), 0x3701)
            );
        }
    }
    assert!(out[1].long_filename.is_none() && out[1].mime_tag.is_none());
    assert_eq!(
        out[2],
        AttachmentProperties {
            storage_path: "/__attach_version1.0_#00000002".into(),
            ..Default::default()
        }
    );
    assert_eq!(resolve(&bytes, A0).unwrap(), b"hello");
    assert_eq!(resolve(&bytes, A1).unwrap(), b"hello");
}
#[test]
fn attachments_non_by_value_and_missing_data_reject_resolution() {
    for method in [0u32, 2, 3, 4, 5, 6, 7, 99, u32::MAX] {
        let (d, ds) = att_bin(0x3701, b"x", None);
        let bytes = build_attach(vec![(
            A0,
            vec![att_entry(att_int(0x3705, method)), att_stream(d, ds)],
        )]);
        // Metadata retains raw method and data index; resolution rejects.
        let out = atts(&bytes).unwrap();
        assert_eq!(out[0].method.as_ref().unwrap().value, method);
        assert!(out[0].data_occurrence_index.is_some());
        assert!(resolve(&bytes, A0).is_err(), "method {method}");
    }
    // Method 1 but no data.
    let bytes = build_attach(vec![(A0, vec![att_entry(att_int(0x3705, 1))])]);
    assert!(atts(&bytes).unwrap()[0].data_occurrence_index.is_none());
    assert!(resolve(&bytes, A0).is_err());
    // No method.
    let (d, ds) = att_bin(0x3701, b"x", None);
    let bytes = build_attach(vec![(A0, vec![att_stream(d, ds)])]);
    assert!(resolve(&bytes, A0).is_err());
    // Unknown path / root / recipient paths.
    assert!(resolve(&bytes, "/").is_err());
    assert!(resolve(&bytes, "/__recip_version1.0_#00000000").is_err());
    assert!(resolve(&bytes, "/nope").is_err());
}
#[test]
fn attachments_wrong_types_sizes_and_malformed_names() {
    // Wrong data type (001F) and wrong declared size.
    let (d, ds) = att_str(0x3701, "not binary");
    let bytes = build_attach(vec![(A0, vec![att_stream(d, ds)])]);
    assert!(inventory(&bytes, &Limits::default()).is_ok());
    assert!(atts(&bytes).is_err());
    let (d, ds) = att_bin(0x3701, b"abc", Some(2));
    let bytes = build_attach(vec![(A0, vec![att_stream(d, ds)])]);
    assert!(inventory(&bytes, &Limits::default()).is_ok());
    assert!(atts(&bytes).is_err());
    assert!(resolve(&bytes, A0).is_err());
    let (good, good_bytes) = att_bin(0x3701, b"good", None);
    let (bad, bad_bytes) = att_bin(0x3701, b"bad", Some(2));
    let mixed = build_attach(vec![
        (A0, vec![att_stream(good, good_bytes)]),
        (A1, vec![att_stream(bad, bad_bytes)]),
    ]);
    assert!(inventory(&mixed, &Limits::default()).is_ok());
    assert!(atts(&mixed).is_err());
    // Wrong method type and String8 filename.
    let bytes = build_attach(vec![(
        A0,
        vec![att_stream(var_entry(0x3705_001F, 6), utf16_stream("1"))],
    )]);
    assert!(inventory(&bytes, &Limits::default()).is_ok());
    assert!(atts(&bytes).is_err());
    let bytes = build_attach(vec![(
        A0,
        vec![att_stream(var_entry(0x3704_001E, 3), b"x\0".to_vec())],
    )]);
    assert!(inventory(&bytes, &Limits::default()).is_ok());
    assert!(atts(&bytes).is_err());
    // Malformed filename (no final NUL).
    let bytes = build_attach(vec![(
        A0,
        vec![att_stream(
            var_entry(0x3704_001F, 4),
            utf16le(&['A' as u16]),
        )],
    )]);
    assert!(atts(&bytes).is_err());
    // Root/recipient same IDs ignored by attachment_properties.
    let root = root_only(vec![att_int(0x3705, 1)]);
    assert!(atts(&root).unwrap().is_empty());
    let bytes = build_attach(vec![(
        "/__recip_version1.0_#00000000",
        vec![att_entry(att_int(0x3705, 1))],
    )]);
    assert!(atts(&bytes).unwrap().is_empty());
}
#[test]
fn attachments_missing_stream_and_malformed_name_are_inventory_errors() {
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    comp.create_storage(A0).unwrap();
    assert!(inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err());
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    comp.create_storage("/__attach_version1.0_bad").unwrap();
    assert!(inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err());
    let mut comp = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    put(&mut comp, "/__properties_version1.0", &[0u8; 32]);
    comp.create_storage("/__ATTACH_version1.0_#00000000")
        .unwrap();
    put(
        &mut comp,
        "/__ATTACH_version1.0_#00000000/__properties_version1.0",
        &[0u8; 8],
    );
    assert!(inventory(&comp.into_inner().into_inner(), &Limits::default()).is_err());
    let duplicate = build_attach(vec![(
        A0,
        vec![att_entry(att_int(0x3705, 1)), att_entry(att_int(0x3705, 2))],
    )]);
    assert!(inventory(&duplicate, &Limits::default()).is_err());
    let (missing, _) = att_bin(0x3701, b"missing", None);
    let missing_data_stream = build_attach(vec![(
        A0,
        vec![att_entry(att_int(0x3705, 1)), att_entry(missing)],
    )]);
    assert!(inventory(&missing_data_stream, &Limits::default()).is_err());
}
#[test]
fn attachments_forged_stale_locator_and_caps_no_partial() {
    let (d, ds) = att_bin(0x3701, b"abc", None);
    let bytes = build_attach(vec![(
        A0,
        vec![att_entry(att_int(0x3705, 1)), att_stream(d, ds)],
    )]);
    let mut inv = inventory(&bytes, &Limits::default()).unwrap();
    inv.occurrences[0].flags = 0xDEAD_BEEF;
    assert!(attachment_properties(&bytes, &inv, &Limits::default()).is_err());
    assert!(resolve_by_value_attachment(&bytes, &inv, A0, &Limits::default()).is_err());
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    // Forged locator on data occurrence.
    let mut forged = inv.clone();
    let di = forged
        .occurrences
        .iter()
        .position(|o| o.property_id == 0x3701)
        .unwrap();
    forged.occurrences[di].locator.len += 1;
    assert!(attachment_properties(&bytes, &forged, &Limits::default()).is_err());
    assert!(resolve_by_value_attachment(&bytes, &forged, A0, &Limits::default()).is_err());
    // Stale inventory.
    let other = build_attach(vec![(A0, vec![att_entry(att_int(0x3705, 2))])]);
    assert!(attachment_properties(&other, &inv, &Limits::default()).is_err());
    assert!(resolve_by_value_attachment(&other, &inv, A0, &Limits::default()).is_err());
    // Caps, and empty-result still verifies.
    let limits = Limits {
        max_input_bytes: 1,
        ..Default::default()
    };
    assert!(matches!(
        attachment_properties(&bytes, &inv, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    assert!(matches!(
        resolve_by_value_attachment(&bytes, &inv, A0, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    let empty = build_attach(vec![]);
    let mut einv = inventory(&empty, &Limits::default()).unwrap();
    einv.entries.clear();
    assert!(attachment_properties(&empty, &einv, &Limits::default()).is_err());
    assert_eq!(atts(&empty).unwrap(), Vec::<AttachmentProperties>::new());
}

fn batch(bytes: &[u8], limits: &Limits) -> Result<Vec<AttachmentResolution>, EvidenceError> {
    let inv = inventory(bytes, limits).expect("inventory should succeed");
    resolve_by_value_attachments(bytes, &inv, limits)
}
#[test]
fn batch_multiple_different_identical_and_empty() {
    let (d0, ds0) = att_bin(0x3701, b"hello", None);
    let (d1, ds1) = att_bin(0x3701, b"hello", None);
    let (d2, ds2) = att_bin(0x3701, b"world", None);
    let (d3, ds3) = att_bin(0x3701, b"", None);
    let bytes = build_attach(vec![
        (A0, vec![att_entry(att_int(0x3705, 1)), att_stream(d0, ds0)]),
        (A1, vec![att_entry(att_int(0x3705, 1)), att_stream(d1, ds1)]),
        (
            "/__attach_version1.0_#00000002",
            vec![att_entry(att_int(0x3705, 1)), att_stream(d2, ds2)],
        ),
        (
            "/__attach_version1.0_#00000003",
            vec![att_entry(att_int(0x3705, 1)), att_stream(d3, ds3)],
        ),
    ]);
    let out = batch(&bytes, &Limits::default()).unwrap();
    assert_eq!(out.len(), 4);
    assert_eq!(
        out[0].status,
        AttachmentBatchStatus::ByValue {
            data: b"hello".to_vec()
        }
    );
    assert_eq!(
        out[1].status,
        AttachmentBatchStatus::ByValue {
            data: b"hello".to_vec()
        }
    );
    assert_ne!(
        out[0].properties.data_occurrence_index,
        out[1].properties.data_occurrence_index
    );
    assert_eq!(
        out[2].status,
        AttachmentBatchStatus::ByValue {
            data: b"world".to_vec()
        }
    );
    // Valid empty bytes is ByValue, not MissingData.
    assert_eq!(
        out[3].status,
        AttachmentBatchStatus::ByValue { data: Vec::new() }
    );
    // Matches single resolver for valid values.
    for (r, path) in out.iter().zip([
        A0,
        A1,
        "/__attach_version1.0_#00000002",
        "/__attach_version1.0_#00000003",
    ]) {
        if let AttachmentBatchStatus::ByValue { data } = &r.status {
            assert_eq!(&resolve(&bytes, path).unwrap(), data);
        }
    }
}
#[test]
fn batch_statuses_preserve_order_and_no_partial_on_error() {
    // Mixed: method1 data, missing method, unsupported 0/2/4/5/6/7/99, method1 missing data, zero-occ storage.
    let mut children: Vec<(&str, AttachProps)> = Vec::new();
    let (d, ds) = att_bin(0x3701, b"x", None);
    children.push((A0, vec![att_entry(att_int(0x3705, 1)), att_stream(d, ds)]));
    let (d, ds) = att_bin(0x3701, b"y", None);
    children.push((A1, vec![att_stream(d, ds)])); // missing method, data present
    let paths = [
        "/__attach_version1.0_#00000002",
        "/__attach_version1.0_#00000003",
        "/__attach_version1.0_#00000004",
        "/__attach_version1.0_#00000005",
        "/__attach_version1.0_#00000006",
        "/__attach_version1.0_#00000007",
        "/__attach_version1.0_#00000008",
    ];
    for (p, m) in paths.into_iter().zip([0u32, 2, 4, 5, 6, 7, 99]) {
        let (d, ds) = att_bin(0x3701, b"z", None);
        children.push((p, vec![att_entry(att_int(0x3705, m)), att_stream(d, ds)]));
    }
    children.push((
        "/__attach_version1.0_#00000009",
        vec![att_entry(att_int(0x3705, 1))],
    )); // missing data
    children.push(("/__attach_version1.0_#0000000A", vec![])); // missing method, no data
    let bytes = build_attach(children);
    let out = batch(&bytes, &Limits::default()).unwrap();
    assert_eq!(out.len(), 11);
    assert_eq!(
        out[0].status,
        AttachmentBatchStatus::ByValue {
            data: b"x".to_vec()
        }
    );
    assert_eq!(out[1].status, AttachmentBatchStatus::MissingMethod);
    for (i, m) in [0u32, 2, 4, 5, 6, 7, 99].into_iter().enumerate() {
        assert_eq!(
            out[2 + i].status,
            AttachmentBatchStatus::UnsupportedMethod { method: m }
        );
    }
    assert_eq!(out[9].status, AttachmentBatchStatus::MissingData);
    assert_eq!(out[10].status, AttachmentBatchStatus::MissingMethod);
    assert_eq!(out[0].properties.storage_path, A0);
    assert_eq!(out[1].properties.storage_path, A1);
    for result in &out[1..] {
        assert!(resolve(&bytes, &result.properties.storage_path).is_err());
    }
    // No partial: bad size in second attachment makes whole batch error.
    let (good, gb) = att_bin(0x3701, b"good", None);
    let (bad, bb) = att_bin(0x3701, b"bad", Some(2));
    let mixed = build_attach(vec![
        (
            A0,
            vec![att_entry(att_int(0x3705, 1)), att_stream(good, gb)],
        ),
        (A1, vec![att_stream(bad, bb)]),
    ]);
    assert!(batch(&mixed, &Limits::default()).is_err());
    let (invalid, data) = att_bin(0x3701, b"bad", Some(2));
    let unsupported_with_invalid_data = build_attach(vec![(
        A0,
        vec![att_entry(att_int(0x3705, 2)), att_stream(invalid, data)],
    )]);
    assert!(inventory(&unsupported_with_invalid_data, &Limits::default()).is_ok());
    assert!(batch(&unsupported_with_invalid_data, &Limits::default()).is_err());
    // Empty inventory -> empty batch, but tampered inv errors.
    let empty = build_attach(vec![]);
    assert_eq!(
        batch(&empty, &Limits::default()).unwrap(),
        Vec::<AttachmentResolution>::new()
    );
    let einv = inventory(&empty, &Limits::default()).unwrap();
    let mut forged = einv.clone();
    forged.entries.clear();
    assert!(resolve_by_value_attachments(&empty, &forged, &Limits::default()).is_err());
}
#[test]
fn batch_forged_tampered_limits_and_cumulative() {
    let (d, ds) = att_bin(0x3701, b"abc", None);
    let bytes = build_attach(vec![(
        A0,
        vec![att_entry(att_int(0x3705, 1)), att_stream(d, ds)],
    )]);
    let inv = inventory(&bytes, &Limits::default()).unwrap();
    let mut forged = inv.clone();
    let di = forged
        .occurrences
        .iter()
        .position(|o| o.property_id == 0x3701)
        .unwrap();
    forged.occurrences[di].locator.len += 1;
    assert!(resolve_by_value_attachments(&bytes, &forged, &Limits::default()).is_err());
    let other = build_attach(vec![(A0, vec![att_entry(att_int(0x3705, 2))])]);
    assert!(resolve_by_value_attachments(&other, &inv, &Limits::default()).is_err());
    // Per-stream limit: stream of 3 bytes with max_stream_bytes=2.
    let limits = Limits {
        max_stream_bytes: 2,
        ..Default::default()
    };
    assert!(matches!(
        resolve_by_value_attachments(&bytes, &inv, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    // Invalid limits (zero).
    let limits = Limits {
        max_input_bytes: 0,
        ..Default::default()
    };
    assert!(resolve_by_value_attachments(&bytes, &inv, &limits).is_err());
    // Cumulative: two 3-byte attachments, max_referenced_bytes=4 (inventory itself probes? inventory uses max_referenced_bytes too, so use 5: each ok, cumulative 6 > 5)
    let (d0, ds0) = att_bin(0x3701, b"abc", None);
    let (d1, ds1) = att_bin(0x3701, b"def", None);
    let two = build_attach(vec![
        (A0, vec![att_entry(att_int(0x3705, 1)), att_stream(d0, ds0)]),
        (A1, vec![att_entry(att_int(0x3705, 1)), att_stream(d1, ds1)]),
    ]);
    let limits = Limits {
        max_referenced_bytes: 5,
        ..Default::default()
    };
    // inventory() itself enforces cumulative referenced bytes, so batch
    // errors before returning anything (no partial success).
    let tinv = inventory(&two, &Limits::default()).unwrap();
    assert!(matches!(
        resolve_by_value_attachments(&two, &tinv, &limits),
        Err(EvidenceError::LimitExceeded { .. })
    ));
    // Wrong type / size already covered via attachment_properties reuse; assert batch errors.
    let (bad, bb) = att_bin(0x3701, b"bad", Some(2));
    let bad_bytes = build_attach(vec![(
        A0,
        vec![att_entry(att_int(0x3705, 1)), att_stream(bad, bb)],
    )]);
    assert!(batch(&bad_bytes, &Limits::default()).is_err());
}
