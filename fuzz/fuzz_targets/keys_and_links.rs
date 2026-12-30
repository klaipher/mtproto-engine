#![no_main]

//! Text the engine takes from others: a proxy secret out of a link someone sent, and a server's RSA key
//! (`help.getCdnConfig`). The first byte chooses which.

use libfuzzer_sys::fuzz_target;
use mtproto_core::crypto::RsaPublicKey;
use mtproto_core::transport::ProxySecret;

fuzz_target!(|data: &[u8]| {
    let Some((&choice, rest)) = data.split_first() else {
        return;
    };
    let truncate = choice & 1 != 0;
    if let Ok(secret) = ProxySecret::from_binary(rest, truncate) {
        look(&secret);
    }
    let text = String::from_utf8_lossy(rest);
    if let Ok(secret) = ProxySecret::from_link(&text, truncate) {
        look(&secret);
    }
    let label = if choice & 2 != 0 { "RSA PUBLIC KEY" } else { "PUBLIC KEY" };
    for pem in [text.clone().into_owned(), format!("-----BEGIN {label}-----\n{text}\n-----END {label}-----")] {
        if let Ok(key) = RsaPublicKey::from_pem(&pem) {
            assert_eq!(key.modulus_be().len(), 256);
        }
    }
});

fn look(secret: &ProxySecret) {
    let _ = secret.proxy_key();
    assert_eq!(secret.emulate_tls(), secret.domain().is_some());
    assert!(secret.domain().is_none_or(|domain| !domain.is_empty()));
}
