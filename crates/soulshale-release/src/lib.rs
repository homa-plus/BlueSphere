//! Whether the files of a Soulshale release or development build are the ones the project
//! published. Each has a `SHA256SUMS` with the hash of every file, signed by the workflow that
//! built it (`SHA256SUMS.sigstore.json`, a keyless Sigstore signature): the signing certificate
//! names the workflow and the tag or branch it ran for. [`verify`] checks that signature and
//! gives the hashes; nothing of a release is used before.
//!
//! Checked are the certificate chain up to Sigstore's certificate authority (built in, valid
//! until October 2031), the workflow and the signature. Sigstore's public log is not asked: its
//! keys change every year, and an old server must still take a new release.

#[cfg(feature = "test-support")]
pub mod test_support;

use std::borrow::Cow;
use std::time::Duration;

use base64::Engine as _;
use rustls_pki_types::{CertificateDer, UnixTime};
use webpki::{EndEntityCert, KeyUsage};
use x509_cert::Certificate;
use x509_cert::der::Decode as _;
use x509_cert::der::oid::ObjectIdentifier;
use x509_cert::ext::pkix::SubjectAltName;
use x509_cert::ext::pkix::name::GeneralName;

/// The file with the hashes of a release's files.
pub const SUMS: &str = "SHA256SUMS";
/// The signature of [`SUMS`].
pub const SIGNATURE: &str = "SHA256SUMS.sigstore.json";
/// Largest [`SUMS`] or [`SIGNATURE`] worth reading.
pub const MAX_SIZE: u64 = 1 << 20;

/// The project's workflows (`<file>@<ref>` appended).
const WORKFLOWS: &str = "https://github.com/hthoene/soulshale/.github/workflows/";
/// Who vouched for the workflow: GitHub Actions.
const ISSUER: &[u8] = b"https://token.actions.githubusercontent.com";
/// The certificate extension that holds the issuer as plain bytes.
const ISSUER_EXTENSION: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.4.1.57264.1.1");
/// The extended key usage "code signing" (1.3.6.1.5.5.7.3.3), DER without its header.
const CODE_SIGNING: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x03];

/// The workflow run that must have signed: the release workflow for the tag `tag`
/// (`v<version>+mc<minecraft>`).
pub fn release_signer(tag: &str) -> String {
    format!("{WORKFLOWS}release.yml@refs/tags/{tag}")
}

/// The workflow that must have signed a development build.
pub fn dev_build_signer() -> String {
    format!("{WORKFLOWS}dev-build.yml@refs/heads/dev")
}

/// The certificate authority signatures are checked against.
#[derive(Debug, Clone)]
pub struct Authority {
    root: Cow<'static, [u8]>,
    intermediate: Cow<'static, [u8]>,
}

impl Authority {
    /// Sigstore's (Fulcio), as in its `trusted_root.json`.
    pub const SIGSTORE: Self = Self {
        root: Cow::Borrowed(include_bytes!("sigstore-root.der")),
        intermediate: Cow::Borrowed(include_bytes!("sigstore-intermediate.der")),
    };
}

/// The hashes of a release's files.
#[derive(Debug, Clone)]
pub struct Sums(String);

impl Sums {
    /// `text` of [`SUMS`] without a check: only for test releases.
    pub fn unchecked(text: String) -> Self {
        Self(text)
    }

    /// The SHA-256 (lower-case hex) of `file`.
    pub fn sha256(&self, file: &str) -> Result<String, String> {
        self.0
            .lines()
            .filter_map(|line| line.split_once(char::is_whitespace))
            .find(|(_, name)| name.trim_start().trim_start_matches('*') == file)
            .map(|(hash, _)| hash.to_ascii_lowercase())
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("{SUMS} names no checksum of {file}"))
    }
}

/// Checks that `signer` signed `sums` (the text of [`SUMS`]) with `signature` (the text of
/// [`SIGNATURE`]) and gives the hashes.
pub fn verify(
    sums: String,
    signature: &[u8],
    signer: &str,
    authority: &Authority,
) -> Result<Sums, String> {
    check(sums.as_bytes(), signature, signer, authority)
        .map_err(|e| format!("the signature of {SUMS} is not valid: {e}"))?;
    Ok(Sums(sums))
}

fn check(data: &[u8], signature: &[u8], signer: &str, authority: &Authority) -> Result<(), String> {
    let bundle: serde_json::Value = serde_json::from_slice(signature).map_err(|e| e.to_string())?;
    let field = |path: &str| {
        let text = bundle
            .pointer(path)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("{path} is missing"))?;
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|e| format!("{path}: {e}"))
    };
    let certificate = field("/verificationMaterial/certificate/rawBytes")?;
    let signature = field("/messageSignature/signature")?;

    let parsed = Certificate::from_der(&certificate).map_err(|e| e.to_string())?;
    let details = parsed.tbs_certificate();
    let certificate = CertificateDer::from(certificate.as_slice());
    let leaf = EndEntityCert::try_from(&certificate).map_err(|e| e.to_string())?;

    let root = CertificateDer::from(authority.root.as_ref());
    let anchor = webpki::anchor_from_trusted_cert(&root).map_err(|e| e.to_string())?;
    // The certificate is valid for the ten minutes in which the workflow signed, so the chain
    // is checked at that time; its key is gone afterwards.
    let signed_at = details.validity().not_before.to_unix_duration();
    leaf.verify_for_usage(
        &[
            webpki::ring::ECDSA_P384_SHA384,
            webpki::ring::ECDSA_P256_SHA256,
        ],
        &[anchor],
        &[CertificateDer::from(authority.intermediate.as_ref())],
        UnixTime::since_unix_epoch(Duration::from_secs(signed_at.as_secs())),
        KeyUsage::required(CODE_SIGNING),
        None,
        None,
    )
    .map_err(|e| format!("its certificate: {e}"))?;

    let (_, names) = details
        .get_extension::<SubjectAltName>()
        .map_err(|e| e.to_string())?
        .ok_or("its certificate names no signer")?;
    let [GeneralName::UniformResourceIdentifier(name)] = names.0.as_slice() else {
        return Err("its certificate names no workflow".to_owned());
    };
    if name.as_str() != signer {
        return Err(format!("signed by {}, not by {signer}", name.as_str()));
    }
    let by_github = details.extensions().is_some_and(|all| {
        all.iter()
            .any(|e| e.extn_id == ISSUER_EXTENSION && e.extn_value.as_bytes() == ISSUER)
    });
    if !by_github {
        return Err("its certificate is not from a GitHub workflow".to_owned());
    }
    leaf.verify_signature(webpki::ring::ECDSA_P256_SHA256, data, &signature)
        .map_err(|_| format!("it was not made for this {SUMS}"))
}
