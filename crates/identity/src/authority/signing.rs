use std::time::Duration;

use rcgen::{
    CertificateParams, DistinguishedName, ExtendedKeyUsagePurpose, IsCa, KeyUsagePurpose, SanType,
    SerialNumber,
};

use super::model::{IdentityAuthority, IssuedCertificate, timestamp};
use crate::{IdentityError, MachineIdentity, csr::parse_request};

impl IdentityAuthority {
    /// Issue only the server-selected identity, using the CSR solely for its proven public key.
    pub fn issue_client(
        &self,
        csr_pem: &str,
        binding: MachineIdentity,
        now: u64,
        lifetime: Duration,
    ) -> Result<IssuedCertificate, IdentityError> {
        binding.ensure_valid()?;
        let ca_expiry = self.ensure_current(now)?;
        if lifetime < Duration::from_mins(1) || lifetime > Duration::from_hours(168) {
            return Err(IdentityError::Invalid);
        }
        let expiry = now
            .checked_add(lifetime.as_secs())
            .ok_or(IdentityError::Invalid)?;
        if expiry > ca_expiry {
            return Err(IdentityError::Expired);
        }
        let mut request = parse_request(csr_pem)?;
        let mut params = CertificateParams::default();
        params.distinguished_name = DistinguishedName::new();
        params.not_before = timestamp(now.saturating_sub(30))?;
        params.not_after = timestamp(expiry)?;
        params.subject_alt_names = vec![SanType::URI(
            binding
                .san_uri()?
                .try_into()
                .map_err(|_| IdentityError::Invalid)?,
        )];
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        params.use_authority_key_identifier_extension = true;
        let mut serial = [0u8; 16];
        getrandom::fill(&mut serial).map_err(|_| IdentityError::Unavailable)?;
        serial[0] = (serial[0] & 0x7f) | 1;
        params.serial_number = Some(SerialNumber::from_slice(&serial));
        request.params = params;
        let certificate = request
            .signed_by(&self.issuer)
            .map_err(|_| IdentityError::Invalid)?;
        let identity = self.verify_peer(certificate.der(), now)?;
        Ok(IssuedCertificate {
            certificate_pem: certificate.pem(),
            certificate_der: certificate.der().to_vec(),
            identity,
        })
    }
}
