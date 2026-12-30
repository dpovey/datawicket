use std::{fs, path::Path};

use datawicket_mcp::{AgentProgram, ClaudeProfile, InstallError, Plan, T3Code};

use super::home::{BRIDGE, Home};

const T3_SETTINGS: &str = ".t3/userdata/settings.json";

#[test]
fn claude_has_every_folder_that_it_has_used() {
    let home = Home::new();
    let usual = ClaudeProfile::Usual;
    assert_eq!(
        ClaudeProfile::all(&home.path("")).unwrap(),
        std::slice::from_ref(&usual)
    );

    for file in [
        ".claude-work/.claude.json",
        ".claude-max/.claude.json",
        // Never used, or not a profile.
        ".claude-empty/settings.json",
        ".claude/.claude.json",
        ".claude-file",
        "claude-other/.claude.json",
    ] {
        home.write((file, "{}"));
    }
    let folder = |name| ClaudeProfile::Folder(home.path(name));
    assert_eq!(
        ClaudeProfile::all(&home.path("")).unwrap(),
        [usual, folder(".claude-max"), folder(".claude-work")]
    );
}

#[test]
fn cursor_is_there_once_it_has_a_folder() {
    let home = Home::new();
    let cursor = home.install(AgentProgram::Cursor);
    assert!(matches!(
        cursor.find_agent(),
        Err(InstallError::NotFound(_))
    ));
    fs::create_dir(home.path(".cursor")).unwrap();
    cursor.find_agent().unwrap();
}

#[test]
fn a_program_that_is_gone_is_not_found_though_its_settings_have_the_entry() {
    let home = Home::new();
    let entry = format!(r#"{{ "mcpServers": {{ "datawicket": {{ "command": "{BRIDGE}" }} }} }}"#);
    home.write((".claude.json", &entry));
    let claude = home.install(AgentProgram::Claude {
        program: "claude-that-is-nowhere".into(),
        profile: ClaudeProfile::Usual,
    });
    assert!(matches!(claude.plan(), Ok(Plan::AlreadyInstalled)));
    assert!(matches!(
        claude.find_agent(),
        Err(InstallError::NotFound(_))
    ));
}

fn t3_code(home: &Home) -> Result<T3Code, InstallError> {
    T3Code::look((&home.path(""), Path::new(BRIDGE)))
}

#[test]
fn t3_code_is_connected_when_it_starts_this_bridge() {
    let home = Home::new();
    assert_eq!(t3_code(&home).unwrap(), T3Code::NotFound);
    fs::create_dir(home.path(".t3")).unwrap();
    assert_eq!(t3_code(&home).unwrap(), T3Code::Found);

    let with = |entry: &str| format!(r#"{{ "mcpServers": {{ "datawicket": {entry} }} }}"#);
    let transport =
        |path| format!(r#"{{ "type": "stdio", "command": "{path}", "args": [], "env": [] }}"#);
    let ours = transport(BRIDGE);
    for (settings, expected) in [
        ("{}".to_owned(), T3Code::Found),
        (
            with(&format!(r#"{{ "enabled": true, "transport": {ours} }}"#)),
            T3Code::Connected,
        ),
        (
            with(&format!(r#"{{ "transport": {ours} }}"#)),
            T3Code::Connected,
        ),
        (
            with(&format!(r#"{{ "enabled": false, "transport": {ours} }}"#)),
            T3Code::Found,
        ),
        (
            with(&format!(r#"{{ "transport": {} }}"#, transport("/old"))),
            T3Code::Found,
        ),
    ] {
        home.write((T3_SETTINGS, &settings));
        assert_eq!(t3_code(&home).unwrap(), expected, "{settings}");
    }
}

#[test]
fn settings_of_t3_code_that_are_not_understood_are_not_guessed_at() {
    let home = Home::new();
    for settings in [
        "{",
        r#"{ "mcpServers": [] }"#,
        r#"{ "mcpServers": { "datawicket": { "enabled": true } } }"#,
    ] {
        home.write((T3_SETTINGS, settings));
        let look = t3_code(&home);
        assert!(matches!(look, Err(InstallError::NotUnderstood(_))));
    }
}
