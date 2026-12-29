//! Start-up for the optional Linux passphrase ([`crate::key_passphrase`]):
//! where this run's passphrase comes from, and the unlocked data key.
//!
//! Only used when no session keyring answers. In order:
//! `--passphrase-file PATH`, then a systemd credential named
//! `witchat-passphrase` (`LoadCredential=`), then the terminal. A box with
//! no `passphrase.json` and no `--passphrase` flag keeps the owner-only
//! plaintext file, as before.
// Linux code; Windows builds it only for its tests.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::app_dirs;
use crate::key_passphrase::{self, Cost, Stored, Unlocked, KEY_LEN, MIN_LEN};
use anyhow::{bail, Context, Result};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use zeroize::Zeroizing;

const FILE: &str = "passphrase.json";
const CREDENTIAL: &str = "witchat-passphrase";
const TRIES: usize = 3;

static UNLOCKED: Mutex<Option<Unlocked>> = Mutex::new(None);

/// The terminal, or a script of answers in tests.
struct Prompt<'a> {
    ask: &'a mut dyn FnMut(&str) -> Result<Zeroizing<String>>,
    tell: &'a mut dyn FnMut(&str) -> Result<()>,
}

/// What the command line asked for.
pub struct Ask {
    pub file: Option<PathBuf>,
    /// `--passphrase`: set one up on the terminal if there is none yet.
    pub prompt: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    File(PathBuf),
    Terminal,
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// No passphrase: the owner-only file, as before.
    Nothing,
    Unlock(Source),
    Create(Source),
    Refuse(&'static str),
}

const LOCKED_NO_TTY: &str = "the keys on this PC are locked with a passphrase. Start witchat from a terminal, or give \
     --passphrase-file PATH, or a systemd credential named witchat-passphrase";
const SETUP_NO_TTY: &str = "--passphrase sets one up on the terminal; with no terminal, use --passphrase-file PATH";

fn plan(configured: bool, file: Option<PathBuf>, credential: Option<PathBuf>, prompt: bool, tty: bool) -> Plan {
    let given = file.or(credential).map(Source::File);
    match (configured, given) {
        (true, Some(source)) => Plan::Unlock(source),
        (true, None) if tty => Plan::Unlock(Source::Terminal),
        (true, None) => Plan::Refuse(LOCKED_NO_TTY),
        (false, Some(source)) => Plan::Create(source),
        (false, None) if prompt && tty => Plan::Create(Source::Terminal),
        (false, None) if prompt => Plan::Refuse(SETUP_NO_TTY),
        (false, None) => Plan::Nothing,
    }
}

fn path() -> Option<PathBuf> {
    app_dirs::data_dir().map(|dir| dir.join(FILE))
}

/// A passphrase guards this profile's keys (unlocked or not yet).
pub fn configured() -> bool {
    path().is_some_and(|p| p.exists())
}

/// This run's data key, once unlocked.
pub fn data_key() -> Option<Zeroizing<[u8; KEY_LEN]>> {
    UNLOCKED.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|u| Zeroizing::new(*u.data))
}

/// Panic wipe: a new data key under the same passphrase.
pub fn rekey() -> Result<()> {
    let mut guard = UNLOCKED.lock().unwrap_or_else(|p| p.into_inner());
    let Some(unlocked) = guard.as_mut() else { bail!("the passphrase is not unlocked") };
    rekey_at(&path().context("no data directory")?, unlocked)
}

fn rekey_at(file: &Path, unlocked: &mut Unlocked) -> Result<()> {
    let stored = unlocked.rekey()?;
    write_stored(file, &stored)
}

/// Runs before anything reads or writes a key. `keyring` is whether a
/// session Secret Service answers; then no passphrase is used at all.
pub fn start(ask: Ask, keyring: bool) -> Result<()> {
    if keyring {
        if ask.file.is_some() || ask.prompt {
            tracing::warn!("a session keyring is running; it protects the keys and the passphrase is not used");
        }
        return Ok(());
    }
    let credential = std::env::var_os("CREDENTIALS_DIRECTORY").map(|dir| PathBuf::from(dir).join(CREDENTIAL));
    let credential = credential.filter(|p| p.exists());
    let tty = std::io::stdin().is_terminal();
    let file = path().context("no data directory for passphrase.json")?;
    let prompt = Prompt { ask: &mut ask_terminal, tell: &mut say };
    let unlocked = match plan(file.exists(), ask.file, credential, ask.prompt, tty) {
        Plan::Nothing => return Ok(()),
        Plan::Refuse(why) => bail!(why),
        Plan::Unlock(source) => unlock(&file, source, prompt)?,
        Plan::Create(source) => create(&file, source, prompt, key_passphrase::COST)?,
    };
    *UNLOCKED.lock().unwrap_or_else(|p| p.into_inner()) = Some(unlocked);
    Ok(())
}

fn unlock(file: &Path, source: Source, prompt: Prompt) -> Result<Unlocked> {
    let text = std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    let stored: Stored = serde_json::from_str(&text).with_context(|| format!("{} is not readable", file.display()))?;
    match source {
        Source::File(from) => key_passphrase::unlock(&stored, &read_file(&from)?),
        Source::Terminal => {
            for attempt in 1..=TRIES {
                let passphrase = (prompt.ask)("witchat passphrase: ")?;
                match key_passphrase::unlock(&stored, &passphrase) {
                    Ok(unlocked) => return Ok(unlocked),
                    Err(err) if attempt < TRIES => (prompt.tell)(&format!("{err}; try again\n"))?,
                    Err(err) => return Err(err),
                }
            }
            bail!("wrong passphrase")
        }
    }
}

fn create(file: &Path, source: Source, prompt: Prompt, cost: Cost) -> Result<Unlocked> {
    let passphrase = match source {
        Source::File(from) => read_file(&from)?,
        Source::Terminal => {
            (prompt.tell)(&format!(
                "No session keyring here, so witchat can lock its keys with a passphrase \
                 (at least {MIN_LEN} characters). It is asked at every start and cannot be recovered.\n"
            ))?;
            let first = (prompt.ask)("new witchat passphrase: ")?;
            let again = (prompt.ask)("type it again: ")?;
            if *first != *again {
                bail!("the two passphrases differ; nothing was changed");
            }
            first
        }
    };
    let (stored, unlocked) = key_passphrase::create(&passphrase, cost)?;
    write_stored(file, &stored)?;
    tracing::info!("keys now sealed with a passphrase");
    Ok(unlocked)
}

/// The first line of a passphrase file; a trailing newline is not part of it.
fn read_file(path: &Path) -> Result<Zeroizing<String>> {
    let text = Zeroizing::new(std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?);
    Ok(Zeroizing::new(first_line(&text).to_string()))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

fn write_stored(file: &Path, stored: &Stored) -> Result<()> {
    crate::private_file::replace_synced(file, &serde_json::to_vec_pretty(stored)?)
}

fn say(text: &str) -> Result<()> {
    let mut err = std::io::stderr();
    err.write_all(text.as_bytes())?;
    Ok(err.flush()?)
}

/// Reads a line with echo off. Refuses rather than show the passphrase.
fn ask_terminal(prompt: &str) -> Result<Zeroizing<String>> {
    say(prompt)?;
    let stty = |arg: &str| Command::new("stty").arg(arg).stdin(Stdio::inherit()).status();
    if !stty("-echo").is_ok_and(|s| s.success()) {
        bail!("could not hide typing on this terminal; use --passphrase-file PATH");
    }
    let mut line = Zeroizing::new(String::new());
    let read = std::io::stdin().lock().read_line(&mut line);
    let _ = stty("echo");
    say("\n")?;
    read.context("read the passphrase")?;
    Ok(Zeroizing::new(first_line(&line).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<PathBuf> {
        Some(PathBuf::from(s))
    }

    #[test]
    fn no_passphrase_and_no_flag_keeps_the_old_file() {
        assert_eq!(plan(false, None, None, false, true), Plan::Nothing);
        assert_eq!(plan(false, None, None, false, false), Plan::Nothing);
    }

    #[test]
    fn a_locked_box_unlocks_from_a_file_then_a_credential_then_the_terminal() {
        assert_eq!(plan(true, p("/f"), p("/c"), false, true), Plan::Unlock(Source::File("/f".into())));
        assert_eq!(plan(true, None, p("/c"), false, true), Plan::Unlock(Source::File("/c".into())));
        assert_eq!(plan(true, None, None, false, true), Plan::Unlock(Source::Terminal));
        assert_eq!(plan(true, None, None, true, false), Plan::Refuse(LOCKED_NO_TTY));
    }

    #[test]
    fn a_passphrase_is_set_up_only_when_asked() {
        assert_eq!(plan(false, p("/f"), None, false, false), Plan::Create(Source::File("/f".into())));
        assert_eq!(plan(false, None, p("/c"), false, false), Plan::Create(Source::File("/c".into())));
        assert_eq!(plan(false, None, None, true, true), Plan::Create(Source::Terminal));
        assert_eq!(plan(false, None, None, true, false), Plan::Refuse(SETUP_NO_TTY));
    }

    const QUICK: Cost = Cost { m_kib: 64, t: 1, p: 1 };

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("witchat-gate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    type Ask<'a> = Box<dyn FnMut(&str) -> Result<Zeroizing<String>> + 'a>;
    type Tell<'a> = Box<dyn FnMut(&str) -> Result<()> + 'a>;

    /// Answers in order; records what was said, and fails past the script.
    fn scripted<'a>(answers: &'a mut Vec<&'static str>, said: &'a mut Vec<String>) -> (Ask<'a>, Tell<'a>) {
        answers.reverse();
        let ask = move |_: &str| answers.pop().map(|a| Zeroizing::new(a.to_string())).context("no more answers");
        let tell = move |text: &str| {
            said.push(text.to_string());
            Ok(())
        };
        (Box::new(ask), Box::new(tell))
    }

    fn set_up(dir: &Path, passphrase: &'static str) -> PathBuf {
        let file = dir.join(FILE);
        let (mut answers, mut said) = (vec![passphrase, passphrase], Vec::new());
        let (mut ask, mut tell) = scripted(&mut answers, &mut said);
        create(&file, Source::Terminal, Prompt { ask: &mut ask, tell: &mut tell }, QUICK).unwrap();
        file
    }

    #[test]
    fn the_terminal_sets_up_a_passphrase_only_when_both_match() {
        let dir = scratch("create");
        let file = dir.join(FILE);
        let (mut answers, mut said) = (vec!["correct horse", "correct horsf"], Vec::new());
        let (mut ask, mut tell) = scripted(&mut answers, &mut said);
        let err = create(&file, Source::Terminal, Prompt { ask: &mut ask, tell: &mut tell }, QUICK).err().unwrap();
        assert!(err.to_string().contains("differ"), "{err}");
        assert!(!file.exists(), "nothing written on a mismatch");
        let made = set_up(&dir, "correct horse");
        let stored: Stored = serde_json::from_str(&std::fs::read_to_string(&made).unwrap()).unwrap();
        assert!(key_passphrase::unlock(&stored, "correct horse").is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_terminal_allows_three_tries() {
        let dir = scratch("tries");
        let file = set_up(&dir, "correct horse");
        let (mut answers, mut said) = (vec!["nope nope", "nope nope", "correct horse"], Vec::new());
        let (mut ask, mut tell) = scripted(&mut answers, &mut said);
        assert!(unlock(&file, Source::Terminal, Prompt { ask: &mut ask, tell: &mut tell }).is_ok());
        drop((ask, tell));
        assert_eq!(said, vec!["wrong passphrase; try again\n"; 2]);

        let (mut answers, mut said) = (vec!["nope nope"; 4], Vec::new());
        let (mut ask, mut tell) = scripted(&mut answers, &mut said);
        let err = unlock(&file, Source::Terminal, Prompt { ask: &mut ask, tell: &mut tell }).err().unwrap();
        assert_eq!(err.to_string(), "wrong passphrase");
        drop((ask, tell));
        assert_eq!(said.len(), 2, "the third miss ends it, without a fourth ask");
        assert_eq!(answers.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_passphrase_file_sets_up_and_unlocks() {
        let dir = scratch("file");
        let file = dir.join(FILE);
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("pass");
        std::fs::write(&from, "correct horse\n").unwrap();
        let (mut answers, mut said) = (Vec::new(), Vec::new());
        let (mut ask, mut tell) = scripted(&mut answers, &mut said);
        let made = create(&file, Source::File(from.clone()), Prompt { ask: &mut ask, tell: &mut tell }, QUICK).unwrap();
        let opened = unlock(&file, Source::File(from.clone()), Prompt { ask: &mut ask, tell: &mut tell }).unwrap();
        assert_eq!(*opened.data, *made.data);
        std::fs::write(&from, "correct horsf\n").unwrap();
        assert!(unlock(&file, Source::File(from), Prompt { ask: &mut ask, tell: &mut tell }).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_rekey_is_written_and_opens_with_the_same_passphrase() {
        let dir = scratch("rekey");
        let file = set_up(&dir, "correct horse");
        let (mut answers, mut said) = (vec!["correct horse"], Vec::new());
        let (mut ask, mut tell) = scripted(&mut answers, &mut said);
        let mut unlocked = unlock(&file, Source::Terminal, Prompt { ask: &mut ask, tell: &mut tell }).unwrap();
        let old = *unlocked.data;
        rekey_at(&file, &mut unlocked).unwrap();
        let stored: Stored = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let reopened = key_passphrase::unlock(&stored, "correct horse").unwrap();
        assert_eq!(*reopened.data, *unlocked.data);
        assert_ne!(*reopened.data, old);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_passphrase_file_gives_its_first_line() {
        assert_eq!(first_line("correct horse\n"), "correct horse");
        assert_eq!(first_line("correct horse\r\nnext"), "correct horse");
        assert_eq!(first_line(""), "");
    }
}
