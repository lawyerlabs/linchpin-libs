use linchpin_plugin_contract::Manifest;
use serde_json::Value;

#[test]
fn approved_manifest_vectors() {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/manifest-schema2-vectors.json")).unwrap();
    let vectors = fixture["vectors"].as_array().unwrap();
    for vector in vectors {
        let result = Manifest::parse(vector["raw"].as_str().unwrap().as_bytes());
        assert_eq!(
            result.is_ok(),
            vector["expected"] == "valid",
            "{}: {result:?}",
            vector["name"]
        );
    }
    for probe in fixture["size_probes"].as_array().unwrap() {
        let base = vectors.iter().find(|x| x["name"] == probe["base"]).unwrap();
        let mut raw = base["raw"].as_str().unwrap().as_bytes().to_vec();
        raw.resize(
            raw.len() + probe["append_ascii_spaces"].as_u64().unwrap() as usize,
            b' ',
        );
        let result = Manifest::parse(&raw);
        assert_eq!(
            result.is_ok(),
            probe["expected"] == "valid",
            "{}: {result:?}",
            probe["name"]
        );
    }
}
