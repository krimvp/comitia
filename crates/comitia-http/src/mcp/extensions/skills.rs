//! Compile in a fixed manifest. The request URI never reaches a filesystem.
use super::{INVALID, Reply, resource};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};

macro_rules! file {
    ($path:literal) => {
        (
            concat!("skill://comitia/", $path),
            include_str!(concat!("../../../../../skills/comitia/", $path)),
        )
    };
}

const FILES: [(&str, &str); 4] = [
    file!("SKILL.md"),
    file!("references/setup.md"),
    file!("references/coordinate.md"),
    file!("references/orchestrate.md"),
];

fn manifest() -> Value {
    let files: Vec<_> = FILES
        .into_iter()
        .map(|(uri, text)| {
            let hash: String = digest(&SHA256, text.as_bytes())
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            json!({"uri":uri,"digest":format!("sha256:{hash}"),"size":text.len()})
        })
        .collect();
    json!({"uri":FILES[0].0, "frontmatter":{
        "name":"comitia", "description":"Connect agents, hand off a task, ask for a review or coordinate several workers through Comitia.",
        "metadata":{"version":"1"}
    }, "resources":files})
}

pub(super) fn handle(method: &Value, params: &Value) -> Reply {
    let mut result = json!({"resultType":"complete","cacheScope":"public","ttlMs":300000});
    if method == "skills/list" && params.get("cursor").is_none() {
        result["skills"] = json!([manifest()]);
    } else if method == "skills/get" && params["uri"] == FILES[0].0 {
        result["skill"] = manifest();
    } else {
        return Err(INVALID);
    }
    Ok(result)
}

pub(super) fn read(uri: &str) -> Reply {
    let (_, text) = FILES.iter().find(|f| f.0 == uri).ok_or(INVALID)?;
    Ok(resource(uri, "text/markdown", text))
}

#[test]
fn frontmatter_matches() {
    let manifest = manifest();
    let fm = &manifest["frontmatter"];
    let expected = format!(
        "---\nname: {}\ndescription: {}\nmetadata:\n  version: \"{}\"\n---\n",
        fm["name"].as_str().unwrap(),
        fm["description"].as_str().unwrap(),
        fm["metadata"]["version"].as_str().unwrap()
    );
    assert!(FILES[0].1.starts_with(&expected));
}
