use linchpin_plugin_contract::{
    Manifest, ResultKind,
    wire::{Response, WireResult, parse_request, parse_response},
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
        assert_eq!(
            result.is_ok(),
            vector["expected"] == "valid",
            "{}: {result:?}",
            vector["name"]
        );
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
        assert_eq!(
            result.is_ok(),
            probe["expected"] == "valid",
            "{}: {result:?}",
            probe["name"]
        );
    }
}
