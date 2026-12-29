use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use serde_json::Value;
use std::{fs, path::Path};

fn decode(value: &Value) -> String {
    String::from_utf8(STANDARD.decode(value.as_str().unwrap()).unwrap()).unwrap()
}

#[test]
#[ignore = "Run after creating the signed NSIS release"]
fn verify_release() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/release/bundle/nsis");
    let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("latest.json")).unwrap()).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(manifest["version"], version);
    assert_eq!(config["version"], version);
    let platform = &manifest["platforms"]["windows-x86_64"];
    let file = format!("win-shell_{version}_x64-setup.exe");
    assert_eq!(
        platform["url"],
        format!("https://github.com/zlaer/win-shell/releases/download/v{version}/{file}")
    );
    let key = PublicKey::decode(&decode(&config["plugins"]["updater"]["pubkey"])).unwrap();
    let sig = Signature::decode(&decode(&platform["signature"])).unwrap();
    let mut bytes = fs::read(dir.join(file)).unwrap();
    key.verify(&bytes, &sig, true).unwrap();
    assert!(sig
        .trusted_comment()
        .split_whitespace()
        .any(|s| s == format!("version:{version}")));
    bytes[0] ^= 1;
    assert!(key.verify(&bytes, &sig, true).is_err());
}
