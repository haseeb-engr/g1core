// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Who may connect over the network.
//!
//! The owner creates a one-time code on the robot (`g1core pair`). Whoever
//! redeems it gets a random token of their own. Only hashes are stored, so the
//! files do not reveal a code or a token. Files are read again whenever they
//! change; withdrawing access therefore works at once. If they cannot be read,
//! nobody gets in.

use anyhow::{ensure, Context, Result};
use aws_lc_rs::rand::SecureRandom;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CODE_MINUTES: u64 = 10;
/// Without characters that are easily confused (0/O, 1/I). 32 of them: 5 bits each.
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// 60 random bits for ten minutes: guessing is hopeless at any network speed.
const CODE_LEN: usize = 12;
const CLIENTS: &str = "clients.json";
const PAIRING: &str = "pairing.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// May see everything and change nothing. The only role so far.
    Viewer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub token_sha256: String,
    pub created_s: u64,
    pub expires_s: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pairing {
    name: String,
    code_sha256: String,
    /// The code ends here.
    until_s: u64,
    /// The access it gives ends here.
    access_until_s: u64,
}

/// Changes whenever the file is replaced.
type Stamp = (u64, i64, i64, u64);

#[derive(Debug)]
pub struct Access {
    dir: PathBuf,
    cache: Mutex<Option<(Stamp, Vec<Client>)>>,
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256(data: &[u8]) -> String {
    hex(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, data).as_ref())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    aws_lc_rs::rand::SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| anyhow::anyhow!("the system gives no random numbers"))?;
    Ok(b)
}

/// Accepts small letters, spaces and missing dashes.
fn normalise(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Writes completely or not at all, readable only by the owner.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    let mut f = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("creating {}", tmp.display()))?;
    f.write_all(data)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

impl Access {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            cache: Mutex::new(None),
        }
    }

    /// Agent and command line may change the files at the same time.
    fn lock(&self) -> Result<File> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let f = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.dir.join("access.lock"))?;
        rustix::fs::flock(&f, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(f)
    }

    fn read_clients(&self) -> Result<Vec<Client>> {
        match std::fs::read(self.dir.join(CLIENTS)) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{CLIENTS} is damaged")),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(e).with_context(|| format!("reading {CLIENTS}")),
        }
    }

    fn write_clients(&self, list: &[Client]) -> Result<()> {
        write_private(&self.dir.join(CLIENTS), &serde_json::to_vec_pretty(list)?)
    }

    /// Creates a code for one person. It replaces any earlier unused code.
    pub fn create_code(&self, name: &str, days: u64) -> Result<String> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 60 && !name.chars().any(char::is_control),
            "the name must have 1 to 60 characters"
        );
        ensure!(
            (1..=3650).contains(&days),
            "days must be between 1 and 3650"
        );
        let code: String = random::<CODE_LEN>()?
            .iter()
            .map(|b| char::from(ALPHABET[usize::from(b & 31)]))
            .collect();
        let _lock = self.lock()?;
        let p = Pairing {
            name: name.into(),
            code_sha256: sha256(code.as_bytes()),
            until_s: now_s() + CODE_MINUTES * 60,
            access_until_s: now_s() + days * 86_400,
        };
        write_private(&self.dir.join(PAIRING), &serde_json::to_vec(&p)?)?;
        Ok(format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]))
    }

    /// The waiting pairing, if `code` fits and is in time.
    fn matching(&self, code: &str) -> Result<Option<Pairing>> {
        let p: Pairing = match std::fs::read(self.dir.join(PAIRING)) {
            Ok(b) => serde_json::from_slice(&b).context("pairing.json is damaged")?,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let fits = sha256(normalise(code).as_bytes()) == p.code_sha256;
        Ok((fits && now_s() < p.until_s).then_some(p))
    }

    /// Exchanges a code for a token. `None`: wrong, used or too late.
    /// Blocks while another process changes the files.
    pub fn redeem(&self, code: &str) -> Result<Option<(Client, String)>> {
        // Wrong codes end here, so strangers never get hold of the lock.
        if self.matching(code)?.is_none() {
            return Ok(None);
        }
        let _lock = self.lock()?;
        let Some(p) = self.matching(code)? else {
            return Ok(None);
        };
        // Used up before the access exists, so that it can never work twice.
        std::fs::remove_file(self.dir.join(PAIRING))?;
        let token = hex(&random::<32>()?);
        let client = Client {
            id: hex(&random::<8>()?),
            name: p.name,
            role: Role::Viewer,
            token_sha256: sha256(token.as_bytes()),
            created_s: now_s(),
            expires_s: p.access_until_s,
        };
        let mut list = self.read_clients()?;
        list.retain(|c| c.expires_s > now_s());
        list.push(client.clone());
        self.write_clients(&list)?;
        Ok(Some((client, token)))
    }

    /// Whose token this is, if it is valid now.
    pub fn check(&self, token: &str) -> Option<Client> {
        match self.lookup(&sha256(token.as_bytes())) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("access refused to everybody: {e:#}");
                None
            }
        }
    }

    fn lookup(&self, hash: &str) -> Result<Option<Client>> {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let stamp = match std::fs::metadata(self.dir.join(CLIENTS)) {
            Ok(m) => (m.ino(), m.mtime(), m.mtime_nsec(), m.len()),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                *cache = None;
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        if cache.as_ref().is_none_or(|c| c.0 != stamp) {
            *cache = None;
            *cache = Some((stamp, self.read_clients()?));
        }
        let list = cache.as_ref().map_or(&[][..], |c| &c.1);
        Ok(list
            .iter()
            .find(|c| c.token_sha256 == hash && c.expires_s > now_s())
            .cloned())
    }

    pub fn list(&self) -> Result<Vec<Client>> {
        self.read_clients()
    }

    /// Returns the removed client, if there was one.
    pub fn revoke(&self, id: &str) -> Result<Option<Client>> {
        let _lock = self.lock()?;
        let mut list = self.read_clients()?;
        let Some(i) = list.iter().position(|c| c.id == id) else {
            return Ok(None);
        };
        let gone = list.remove(i);
        self.write_clients(&list)?;
        Ok(Some(gone))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> (tempfile::TempDir, Access) {
        let d = tempfile::tempdir().unwrap();
        let a = Access::new(d.path());
        (d, a)
    }

    #[test]
    fn a_code_works_once() {
        let (_d, a) = new();
        assert!(a.redeem("AAAA").unwrap().is_none());
        let code = a.create_code("Anna", 1).unwrap();
        assert!(a.redeem("2222-2222-2222").unwrap().is_none());
        let (c, token) = a
            .redeem(&format!(" {} ", code.to_lowercase().replace('-', "")))
            .unwrap()
            .unwrap();
        assert_eq!((c.name.as_str(), c.role), ("Anna", Role::Viewer));
        assert!(a.redeem(&code).unwrap().is_none());
        assert_eq!(a.check(&token), Some(c));
        assert!(a.check("").is_none() && a.check(&token[1..]).is_none());
    }

    #[test]
    fn a_new_code_replaces_the_old_and_late_codes_fail() {
        let (d, a) = new();
        let first = a.create_code("A", 1).unwrap();
        let second = a.create_code("B", 1).unwrap();
        assert!(a.redeem(&first).unwrap().is_none());
        let p = d.path().join(PAIRING);
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        v["until_s"] = 1.into();
        std::fs::write(&p, v.to_string()).unwrap();
        assert!(a.redeem(&second).unwrap().is_none());
    }

    #[test]
    fn withdrawn_and_expired_access_ends_at_once() {
        let (d, a) = new();
        let (c, token) = a.redeem(&a.create_code("A", 1).unwrap()).unwrap().unwrap();
        // Another process, as with the command line.
        let other = Access::new(d.path());
        assert!(a.check(&token).is_some());
        assert_eq!(other.revoke(&c.id).unwrap(), Some(c));
        assert!(a.check(&token).is_none());

        let (mut c, token) = a.redeem(&a.create_code("A", 1).unwrap()).unwrap().unwrap();
        c.expires_s = 1;
        a.write_clients(&[c]).unwrap();
        assert!(a.check(&token).is_none());
    }

    #[test]
    fn damaged_files_let_nobody_in_and_secrets_are_not_stored() {
        let (d, a) = new();
        let code = a.create_code("A", 1).unwrap();
        let on_disk = std::fs::read_to_string(d.path().join(PAIRING)).unwrap();
        assert!(!on_disk.contains(&normalise(&code)));
        let (_, token) = a.redeem(&code).unwrap().unwrap();
        let p = d.path().join(CLIENTS);
        assert!(!std::fs::read_to_string(&p).unwrap().contains(&token));
        assert_eq!(std::fs::metadata(&p).unwrap().mode() & 0o777, 0o600);
        assert!(a.check(&token).is_some());
        std::fs::write(&p, "[{").unwrap();
        assert!(a.check(&token).is_none());
        assert!(a.revoke("x").is_err(), "must not overwrite a damaged file");
    }

    #[test]
    fn names_are_checked() {
        let (_d, a) = new();
        for bad in ["", "  ", "a\nb", &"x".repeat(61)] {
            assert!(a.create_code(bad, 1).is_err());
        }
        assert!(a.create_code("A", 0).is_err());
    }
}
