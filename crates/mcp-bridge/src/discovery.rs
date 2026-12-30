//! Which agent programs are on this Mac. Only looks for files, and runs nothing.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{
    InstallError, SERVER_NAME,
    config::{ConfigError, SERVERS, is_only, member, read, read_file},
    file_error,
};

const CLAUDE_FILE: &str = ".claude.json";
const OTHER_CLAUDE_FOLDERS: &str = ".claude-";

/// Settings of Claude Code. People who have several accounts give each a folder, and say which one
/// to use with `CLAUDE_CONFIG_DIR`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClaudeProfile {
    /// What it uses without that variable.
    Usual,
    Folder(PathBuf),
}

impl ClaudeProfile {
    /// The usual one, and every folder next to it that Claude Code has used, such as
    /// `~/.claude-work`. The variable can name any other folder, and nothing lists those.
    pub fn all(home: &Path) -> Result<Vec<Self>, InstallError> {
        let entries = home.read_dir().map_err(file_error(home))?;
        let entries: Vec<_> = entries
            .collect::<io::Result<_>>()
            .map_err(file_error(home))?;
        let named = entries.iter().filter(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with(OTHER_CLAUDE_FOLDERS)
        });
        let used = named
            .map(std::fs::DirEntry::path)
            .filter(|folder| folder.join(CLAUDE_FILE).is_file());
        let mut all: Vec<_> = used.map(Self::Folder).chain([Self::Usual]).collect();
        all.sort();
        Ok(all)
    }

    pub(crate) fn file(&self, home: &Path) -> PathBuf {
        match self {
            Self::Usual => home.join(CLAUDE_FILE),
            Self::Folder(folder) => folder.join(CLAUDE_FILE),
        }
    }
}

pub(crate) fn find_cursor(home: &Path) -> Result<(), InstallError> {
    let folder = home.join(".cursor");
    match folder.is_dir() {
        true => Ok(()),
        false => Err(InstallError::NotFound(folder)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum T3Code {
    NotFound,
    Found,
    /// It starts this program.
    Connected,
}

impl T3Code {
    /// Its settings are read and never written, because the format is its own. When they are not
    /// understood, that is an error and not a guess.
    pub fn look((home, bridge): (&Path, &Path)) -> Result<Self, InstallError> {
        let folder = home.join(".t3");
        if !folder.is_dir() {
            return Ok(Self::NotFound);
        }
        let file = folder.join("userdata/settings.json");
        let Some(settings) = read_file(&file)? else {
            return Ok(Self::Found);
        };
        let bridge = bridge
            .to_str()
            .ok_or_else(|| InstallError::Path(bridge.to_owned()))?;
        let starts_us = starts((&settings, bridge)).map_err(|error| error.in_file(&file))?;
        Ok(match starts_us {
            true => Self::Connected,
            false => Self::Found,
        })
    }
}

fn starts((settings, bridge): (&str, &str)) -> Result<bool, ConfigError> {
    let Some(settings) = read(settings)?.object_value() else {
        return Ok(false);
    };
    let Some(servers) = member((&settings, SERVERS))? else {
        return Ok(false);
    };
    let servers = servers.object_value().ok_or(ConfigError::NotUnderstood)?;
    let Some(server) = member((&servers, SERVER_NAME))? else {
        return Ok(false);
    };
    let server = server.object_value().ok_or(ConfigError::NotUnderstood)?;
    let is_on = match member((&server, "enabled"))? {
        Some(enabled) => enabled
            .value()
            .and_then(|value| value.as_boolean_lit())
            .ok_or(ConfigError::NotUnderstood)?
            .value(),
        None => true,
    };
    let transport = member((&server, "transport"))?.and_then(|it| it.object_value());
    let transport = transport.ok_or(ConfigError::NotUnderstood)?;
    Ok(is_on && is_only((&transport, bridge)))
}
