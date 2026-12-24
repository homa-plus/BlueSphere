//! A certificate authority and signer of its own, so tests can sign releases they make up.

use base64::Engine as _;
use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, CertificateParams, CustomExtension, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, PKCS_ECDSA_P256_SHA256, PKCS_ECDSA_P384_SHA384, SanType, SigningKey as _,
};

use crate::{Authority, ISSUER};

/// Signs like Sigstore, with an authority nobody else trusts.
#[derive(Debug)]
pub struct Signer {
    authority: Authority,
    intermediate: Issuer<'static, KeyPair>,
}

impl Signer {
    /// A new authority.
    pub fn new() -> Result<Self, rcgen::Error> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate_for(&PKCS_ECDSA_P384_SHA384)?;
        let root = params.self_signed(&key)?;
        let root_issuer = Issuer::new(params, key);

        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "test-intermediate");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::CodeSigning];
        let key = KeyPair::generate_for(&PKCS_ECDSA_P384_SHA384)?;
        let intermediate = params.signed_by(&key, &root_issuer)?;
        Ok(Self {
            authority: Authority {
                root: root.der().to_vec().into(),
                intermediate: intermediate.der().to_vec().into(),
            },
            intermediate: Issuer::new(params, key),
        })
    }

    /// What [`crate::verify`] needs to accept this signer.
    pub fn authority(&self) -> Authority {
        self.authority.clone()
    }

    /// The signature file of `data`, signed as the workflow run `signer`.
    pub fn sign(&self, data: &[u8], signer: &str) -> Result<Vec<u8>, rcgen::Error> {
        self.sign_from(data, signer, ISSUER)
    }

    /// [`Self::sign`] with another issuer in the certificate.
    pub fn sign_from(
        &self,
        data: &[u8],
        signer: &str,
        issuer: &[u8],
    ) -> Result<Vec<u8>, rcgen::Error> {
        let mut params = CertificateParams::default();
        params.subject_alt_names = vec![SanType::URI(Ia5String::try_from(signer)?)];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::CodeSigning];
        params.custom_extensions = vec![CustomExtension::from_oid_content(
            &[1, 3, 6, 1, 4, 1, 57264, 1, 1],
            issuer.to_vec(),
        )];
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let certificate = params.signed_by(&key, &self.intermediate)?;
        let base64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(serde_json::json!({
            "verificationMaterial": {"certificate": {"rawBytes": base64(certificate.der())}},
            "messageSignature": {"signature": base64(&key.sign(data)?)},
        })
        .to_string()
        .into_bytes())
    }
}
