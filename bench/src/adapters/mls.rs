//! OpenMLS room-commit analogue: create and merge an add-member commit.

use anyhow::{Context, Result};
use openmls::prelude::*;
use sew_mls_crypto::{MlsProvider, SignatureKeyPair};

const CIPHERSUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

fn credential(
    identity: &[u8],
    provider: &MlsProvider,
) -> Result<(CredentialWithKey, SignatureKeyPair)> {
    let credential = BasicCredential::new(identity.to_vec());
    let signer = SignatureKeyPair::new(CIPHERSUITE.signature_algorithm())
        .context("openmls signature key")?;
    signer
        .store(provider.storage())
        .context("openmls signature key store")?;
    let credential_with_key = CredentialWithKey {
        credential: credential.into(),
        signature_key: signer.public().into(),
    };
    Ok((credential_with_key, signer))
}

/// A one-member group plus a fresh key package for the member being added.
pub struct MlsCommitSetup {
    provider: MlsProvider,
    signer: SignatureKeyPair,
    group: MlsGroup,
    new_member: KeyPackage,
}

impl MlsCommitSetup {
    pub fn new() -> Result<Self> {
        let provider = MlsProvider::new();
        let (credential_with_key, signer) = credential(b"alice", &provider)?;
        let group = MlsGroup::new(
            &provider,
            &signer,
            &MlsGroupCreateConfig::default(),
            credential_with_key,
        )
        .context("openmls create group")?;

        let bob_provider = MlsProvider::new();
        let (bob_credential, bob_signer) = credential(b"bob", &bob_provider)?;
        let new_member = KeyPackage::builder()
            .build(CIPHERSUITE, &bob_provider, &bob_signer, bob_credential)
            .context("openmls key package")?
            .key_package()
            .clone();

        Ok(Self {
            provider,
            signer,
            group,
            new_member,
        })
    }

    /// Produce the add-member commit and welcome, leaving it staged.
    pub fn stage_add_member(&mut self) -> Result<(MlsMessageOut, MlsMessageOut)> {
        let (commit, welcome, _group_info) = self
            .group
            .add_members(
                &self.provider,
                &self.signer,
                std::slice::from_ref(&self.new_member),
            )
            .context("openmls add member")?;
        Ok((commit, welcome))
    }

    /// Apply the staged commit on the committer's side.
    pub fn merge(&mut self) -> Result<()> {
        self.group
            .merge_pending_commit(&self.provider)
            .context("openmls merge commit")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_member_commit_merges() {
        let mut setup = MlsCommitSetup::new().expect("mls setup");
        let (commit, welcome) = setup.stage_add_member().expect("add member");
        setup.merge().expect("merge");
        assert!(!commit.to_bytes().expect("commit bytes").is_empty());
        assert!(!welcome.to_bytes().expect("welcome bytes").is_empty());
    }
}
