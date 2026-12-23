//! `verify <SHA256SUMS> <SHA256SUMS.sigstore.json> <tag|dev>`: the check the server makes before
//! it takes a file of a release, for the workflows that publish one.

use soulshale_release::{Authority, dev_build_signer, release_signer, verify};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [sums, signature, tag] = args.as_slice() else {
        return Err("usage: verify <SHA256SUMS> <SHA256SUMS.sigstore.json> <tag|dev>".to_owned());
    };
    let signer = if tag == "dev" {
        dev_build_signer()
    } else {
        release_signer(tag)
    };
    let text = std::fs::read_to_string(sums).map_err(|e| format!("{sums}: {e}"))?;
    let bundle = std::fs::read(signature).map_err(|e| format!("{signature}: {e}"))?;
    verify(text, &bundle, &signer, &Authority::SIGSTORE)?;
    println!("{sums}: signed by {signer}");
    Ok(())
}
