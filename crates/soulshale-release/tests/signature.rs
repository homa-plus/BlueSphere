//! The signature check against a published release and against signatures made up here.

use soulshale_release::test_support::Signer;
use soulshale_release::{Authority, dev_build_signer, release_signer, verify};

const SUMS: &str = include_str!("data/SHA256SUMS");
const SIGNATURE: &[u8] = include_bytes!("data/SHA256SUMS.sigstore.json");
const TAG: &str = "v0.1.0-beta.36+mc26.4.1";

fn error(sums: &str, signature: &[u8], signer: &str, authority: &Authority) -> String {
    verify(sums.to_owned(), signature, signer, authority)
        .err()
        .unwrap_or_else(|| "accepted".to_owned())
}

#[test]
fn a_published_release_is_accepted() {
    let sums = verify(
        SUMS.to_owned(),
        SIGNATURE,
        &release_signer(TAG),
        &Authority::SIGSTORE,
    )
    .expect("the release's own signature");
    assert_eq!(
        sums.sha256("soulshale-0.1.0-beta.36-mc26.4.1-linux-x86_64")
            .as_deref(),
        Ok("8db4375dafb7cc2cc22dc06b973d6d3e6ee8632d8b8106fa1eacb4b0c657ae65")
    );
    assert!(sums.sha256("soulshale").is_err());
}

#[test]
fn changed_sums_another_tag_and_another_authority_are_refused() {
    let signer = release_signer(TAG);
    let sigstore = Authority::SIGSTORE;
    let changed = SUMS.replacen('8', "9", 1);
    assert!(error(&changed, SIGNATURE, &signer, &sigstore).contains("was not made for this"));
    let other = release_signer("v0.1.0-beta.37+mc26.4.1");
    assert!(error(SUMS, SIGNATURE, &other, &sigstore).contains("signed by"));
    assert!(error(SUMS, SIGNATURE, &dev_build_signer(), &sigstore).contains("signed by"));
    assert!(error(SUMS, b"{}", &signer, &sigstore).contains("is missing"));
    assert!(error(SUMS, b"", &signer, &sigstore).contains("not valid"));

    let own = Signer::new().expect("a test authority");
    let forged = own.sign(SUMS.as_bytes(), &signer).expect("signed");
    assert!(error(SUMS, &forged, &signer, &sigstore).contains("its certificate"));
    assert!(error(SUMS, SIGNATURE, &signer, &own.authority()).contains("its certificate"));
    assert_eq!(error(SUMS, &forged, &signer, &own.authority()), "accepted");
    let elsewhere = own
        .sign_from(SUMS.as_bytes(), &signer, b"https://example.org")
        .expect("signed");
    assert!(error(SUMS, &elsewhere, &signer, &own.authority()).contains("GitHub"));
}
