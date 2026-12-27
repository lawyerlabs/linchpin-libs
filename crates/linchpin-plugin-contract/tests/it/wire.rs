use linchpin_plugin_contract::{
    Manifest, ResultKind,
    wire::{Response, WireError, WireResult, parse_request, parse_response},
};
use serde_json::Value;

#[test]
fn approved_wire_vectors() {
    let manifest_fixture: Value =
        serde_json::from_str(include_str!("../fixtures/manifest-schema2-vectors.json")).unwrap();
    let manifest = Manifest::parse(
        manifest_fixture["vectors"][0]["raw"]
            .as_str()
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let action = manifest.action("research_case").unwrap();
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/wire-v2-vectors.json")).unwrap();
    let vectors = fixture["vectors"].as_array().unwrap();
    let check = |vector: &Value, request: &[u8], response: &[u8]| {
        let kind = if vector["name"] == "status_accepted_valid" {
            ResultKind::StatusV1
        } else {
            ResultKind::CardV1
        };
        parse_request(request, &manifest, action.id()).and_then(|_| {
            parse_response(
                vector["http_status"].as_u64().unwrap() as u16,
                response,
                kind,
                action.operation(),
                manifest.link_hosts(),
            )
        })
    };
    for vector in vectors {
        let result = check(
            vector,
            vector["request_raw"].as_str().unwrap().as_bytes(),
            vector["response_raw"].as_str().unwrap().as_bytes(),
        );
        assert_wire_result(vector, &result);
        if vector["expected_link"] == "suppressed" {
            let Response::Success(WireResult::Card { sections, .. }) = result.unwrap() else {
                panic!("expected a card");
            };
            assert!(
                sections
                    .iter()
                    .flat_map(|section| &section.items)
                    .all(|item| item.url.is_none())
            );
        }
    }
    for probe in fixture["size_probes"].as_array().unwrap() {
        let base = vectors.iter().find(|x| x["name"] == probe["base"]).unwrap();
        let mut request = base["request_raw"].as_str().unwrap().as_bytes().to_vec();
        let mut response = base["response_raw"].as_str().unwrap().as_bytes().to_vec();
        let raw = if probe["side"] == "request_raw" {
            &mut request
        } else {
            &mut response
        };
        raw.resize(
            raw.len() + probe["append_ascii_spaces"].as_u64().unwrap() as usize,
            b' ',
        );
        let result = check(base, &request, &response);
        assert_wire_result(probe, &result);
    }
}

fn assert_wire_result(vector: &Value, result: &Result<Response, WireError>) {
    use WireError::*;
    let matches = match vector["reason"].as_str() {
        None => vector["expected"] == "valid" && result.is_ok(),
        // The legacy response also has undeclared members, so envelope decoding fails first.
        Some("unsupported_wire_version")
            if vector["name"] == "malformed_legacy_canlii_provenance_data_invalid" =>
        {
            matches!(result, Err(InvalidFormat { .. }))
        }
        Some("unsupported_wire_version") => matches!(result, Err(UnsupportedVersion)),
        Some("undeclared_input" | "missing_input") => matches!(result, Err(InvalidInputs)),
        Some("status_code_mismatch") => matches!(result, Err(StatusMismatch)),
        Some("source_operation_mismatch") => matches!(result, Err(InvalidSource)),
        Some("request_exceeds_64_kib" | "response_exceeds_64_kib") => {
            matches!(result, Err(TooLarge))
        }
        Some(
            "request_extra_member"
            | "duplicate_key"
            | "response_extra_member"
            | "unknown_error_code"
            | "unknown_card_key"
            | "missing_source"
            | "unknown_field"
            | "missing_section_field"
            | "missing_item_text",
        ) => matches!(result, Err(InvalidFormat { .. })),
        reason => panic!("unrecognised wire vector reason: {reason:?}"),
    };
    assert!(
        matches,
        "{}: expected {}, got {result:?}",
        vector["name"], vector["reason"]
    );
}
