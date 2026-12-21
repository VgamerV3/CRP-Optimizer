use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use rusqlite::{params, Connection, ErrorCode};
use serde_json::{json, Value};

use crate::backup::BackupState;
use crate::minecraft::launchers::{LauncherKind, CRP_INSTANCE_NAME, CRP_VERSION_ID};
use crate::minecraft::mods::{
    write_fabric_version_json_named, TARGET_FABRIC_LOADER, TARGET_MC_VERSION,
};
use crate::paths::AppPaths;

/// Removes `-Xms*` and `-Xmx*` tokens so multi-instance launchers can manage heap via
/// their own memory fields without passing conflicting flags to the JVM.
pub fn strip_heap_flags(jvm_args: &str) -> String {
    jvm_args
        .split_whitespace()
        .filter(|tok| !tok.starts_with("-Xmx") && !tok.starts_with("-Xms"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits JVM flags into an argument array for JSON/SQLite launcher configs.
pub fn split_jvm_args(jvm_args: &str) -> Vec<String> {
    jvm_args
        .split_whitespace()
        .filter(|tok| !tok.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// Registers or updates the dedicated `crpoptimizer` version/instance for the given launcher.
/// When `javaw_path` is empty, Java overrides are omitted until Temurin Java 25 is installed.
#[allow(clippy::too_many_arguments)]
pub fn register_crpoptimizer_instance(
    kind: LauncherKind,
    game_dir: &Path,
    javaw_path: &Path,
    ram_mb: u64,
    jvm_args: &str,
    fabric_profile_json: Option<&Value>,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, String> {
    match kind {
        LauncherKind::Official
        | LauncherKind::TLauncher
        | LauncherKind::SKLauncher
        | LauncherKind::MohistOrCustom => register_dot_mc_profile(
            kind,
            game_dir,
            javaw_path,
            jvm_args,
            fabric_profile_json,
            paths,
            backup_state,
        ),
        LauncherKind::ModrinthApp => register_modrinth_instance(
            game_dir,
            javaw_path,
            ram_mb,
            jvm_args,
            paths,
            backup_state,
        ),
        LauncherKind::PrismLauncher | LauncherKind::MultiMc => register_prism_like_instance(
            kind,
            game_dir,
            javaw_path,
            ram_mb,
            jvm_args,
            paths,
            backup_state,
        ),
        LauncherKind::ATLauncher => register_atlauncher_instance(
            game_dir,
            javaw_path,
            ram_mb,
            jvm_args,
            fabric_profile_json,
            paths,
            backup_state,
        ),
        LauncherKind::CurseForge => register_curseforge_instance(
            game_dir,
            ram_mb,
            jvm_args,
            paths,
            backup_state,
        ),
        _ => Ok(format!(
            "{} foloseste profil gestionat propriu. Copiaza calea Java ({}) si argumentele JVM in setarile launcher-ului.",
            kind.display_name(),
            javaw_path.display()
        )),
    }
}

fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("crp.tmp");
    fs::write(&tmp, content).map_err(|e| e.to_string())?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn has_java_path(javaw_path: &Path) -> bool {
    !javaw_path.as_os_str().is_empty()
}

fn backup_file_if_present(
    backup_key: &str,
    backup_tag: &str,
    target: &Path,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<(), String> {
    let slot = paths.backup_file_slot(backup_tag, target);
    backup_state
        .backup_file_once(backup_key, target, &slot)
        .map_err(|e| e.to_string())
}

fn register_dot_mc_profile(
    kind: LauncherKind,
    game_dir: &Path,
    javaw_path: &Path,
    jvm_args: &str,
    fabric_profile_json: Option<&Value>,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, String> {
    fs::create_dir_all(game_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(game_dir.join("mods")).map_err(|e| e.to_string())?;

    if let Some(profile) = fabric_profile_json {
        write_fabric_version_json_named(game_dir, profile).map_err(|e| e.to_string())?;
    }

    let profiles_file = game_dir.join("launcher_profiles.json");
    if profiles_file.exists() || matches!(kind, LauncherKind::Official | LauncherKind::SKLauncher) {
        if profiles_file.exists() {
            backup_file_if_present(
                "launcher_profiles_json",
                "launcher_profiles",
                &profiles_file,
                paths,
                backup_state,
            )?;
        }

        let mut root: Value = if profiles_file.exists() {
            let raw = fs::read_to_string(&profiles_file).map_err(|e| e.to_string())?;
            serde_json::from_str(&raw).map_err(|e| e.to_string())?
        } else {
            json!({ "profiles": {} })
        };

        let profiles = root
            .as_object_mut()
            .ok_or_else(|| "Format JSON invalid in launcher_profiles.json".to_string())?
            .entry("profiles")
            .or_insert_with(|| json!({}));

        if let Some(map) = profiles.as_object_mut() {
            // Remove legacy profile key so users only see one clean crpoptimizer entry.
            map.remove("cartier-rp-26.3");

            let profile = map
                .entry(CRP_INSTANCE_NAME.to_string())
                .or_insert_with(|| {
                    json!({
                        "name": CRP_INSTANCE_NAME,
                        "type": "custom",
                        "lastVersionId": CRP_VERSION_ID,
                        "icon": "Furnace"
                    })
                });

            if let Some(obj) = profile.as_object_mut() {
                obj.insert("name".into(), Value::String(CRP_INSTANCE_NAME.into()));
                obj.insert("type".into(), Value::String("custom".into()));
                obj.insert(
                    "lastVersionId".into(),
                    Value::String(CRP_VERSION_ID.into()),
                );
                if has_java_path(javaw_path) {
                    obj.insert(
                        "javaDir".into(),
                        Value::String(javaw_path.to_string_lossy().to_string()),
                    );
                }
                if !jvm_args.trim().is_empty() {
                    obj.insert("javaArgs".into(), Value::String(jvm_args.to_string()));
                }
            }
        }

        let formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
        write_file_atomic(&profiles_file, &formatted)?;
    }

    if kind == LauncherKind::TLauncher {
        let tl_profiles = game_dir.join("TLauncherProfiles.json");
        if tl_profiles.exists() {
            backup_file_if_present(
                "tlauncher_profiles_json",
                "tlauncher_profiles",
                &tl_profiles,
                paths,
                backup_state,
            )?;
        }
    }

    Ok(format!(
        "Versiunea/profilul '{}' (Fabric {} / MC {}) a fost configurat pentru {} in {}.",
        CRP_VERSION_ID,
        TARGET_FABRIC_LOADER,
        TARGET_MC_VERSION,
        kind.display_name(),
        game_dir.display()
    ))
}

fn modrinth_root_and_folder(game_dir: &Path) -> (PathBuf, String) {
    let folder_name = game_dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(CRP_INSTANCE_NAME)
        .to_string();

    if let Some(parent) = game_dir.parent() {
        let parent_name = parent
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if parent_name.eq_ignore_ascii_case("profiles")
            || parent_name.eq_ignore_ascii_case("instances")
        {
            if let Some(root) = parent.parent() {
                return (root.to_path_buf(), folder_name);
            }
        }
        return (parent.to_path_buf(), folder_name);
    }

    (game_dir.to_path_buf(), folder_name)
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    if !table
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("Nume de tabel SQLite invalid.".into());
    }
    let sql = format!("PRAGMA table_info({})", table);
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?;
    let mut cols = HashSet::new();
    for r in rows {
        cols.insert(r.map_err(|e| e.to_string())?);
    }
    Ok(cols)
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    let exists: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |row| row.get(0),
        )
        .ok();
    Ok(exists.is_some())
}

fn register_modrinth_instance(
    game_dir: &Path,
    javaw_path: &Path,
    ram_mb: u64,
    jvm_args: &str,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, String> {
    fs::create_dir_all(game_dir.join("mods")).map_err(|e| e.to_string())?;
    fs::create_dir_all(game_dir.join("config")).map_err(|e| e.to_string())?;

    let (modrinth_root, folder_name) = modrinth_root_and_folder(game_dir);
    let db_path = modrinth_root.join("app.db");
    if !db_path.exists() {
        return Ok(format!(
            "Folderul '{}' a fost pregatit in {}. Deschide Modrinth App o data, inchide-l si apasa din nou Aplicare pentru inregistrarea in baza de date.",
            folder_name,
            game_dir.display()
        ));
    }

    if let Ok(meta) = fs::metadata(&db_path) {
        if meta.len() < 50 * 1024 * 1024 {
            backup_file_if_present(
                "modrinth_app_db",
                "modrinth_app_db",
                &db_path,
                paths,
                backup_state,
            )?;
        }
    }

    let mut conn = Connection::open(&db_path).map_err(|e| map_sqlite_error(e, &db_path))?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|e| map_sqlite_error(e, &db_path))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| map_sqlite_error(e, &db_path))?;

    let has_instances = table_exists(&conn, "instances")?;
    let has_profiles = table_exists(&conn, "profiles")?;
    let now = Utc::now().timestamp();
    let stripped_args = split_jvm_args(&strip_heap_flags(jvm_args));
    let args_json = serde_json::to_string(&stripped_args).map_err(|e| e.to_string())?;
    let java_opt: Option<String> = if has_java_path(javaw_path) {
        Some(javaw_path.to_string_lossy().to_string())
    } else {
        None
    };

    if has_instances {
        upsert_modrinth_instances_schema(
            &mut conn,
            &db_path,
            &folder_name,
            now,
            java_opt.as_deref(),
            &stripped_args,
            ram_mb,
        )?;
    } else if has_profiles {
        upsert_modrinth_profiles_schema(
            &mut conn,
            &db_path,
            &folder_name,
            now,
            java_opt.as_deref(),
            &args_json,
            ram_mb,
        )?;
    } else {
        return Err(
            "Schema bazei de date Modrinth App nu contine tabelele 'instances' sau 'profiles'."
                .into(),
        );
    }

    Ok(format!(
        "Instanta '{}' (Fabric {} / MC {}) a fost inregistrata in Modrinth App ({}).",
        CRP_INSTANCE_NAME,
        TARGET_FABRIC_LOADER,
        TARGET_MC_VERSION,
        db_path.display()
    ))
}

fn map_sqlite_error(err: rusqlite::Error, db_path: &Path) -> String {
    if let rusqlite::Error::SqliteFailure(inner, _) = &err {
        if matches!(inner.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) {
            return "Modrinth App este deschis si blocheaza baza de date. Inchide Modrinth App si incearca din nou.".into();
        }
    }
    format!("Eroare SQLite ({}): {}", db_path.display(), err)
}

fn upsert_modrinth_instances_schema(
    conn: &mut Connection,
    db_path: &Path,
    folder_name: &str,
    now: i64,
    java_path: Option<&str>,
    extra_launch_args: &[String],
    ram_mb: u64,
) -> Result<(), String> {
    let inst_cols = table_columns(conn, "instances")?;
    let has_links = table_exists(conn, "instance_links")?;
    let has_overrides = table_exists(conn, "instance_launch_overrides")?;
    let has_csets = table_exists(conn, "instance_content_sets")?;
    let has_feat = inst_cols.contains("launcher_feature_version");
    let has_channel = inst_cols.contains("update_channel");

    let tx = conn.transaction().map_err(|e| map_sqlite_error(e, db_path))?;

    let existing: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT id, applied_content_set_id FROM instances WHERE path = ?1",
            [folder_name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok();

    let (inst_id, cset_id) = match existing {
        Some((id, existing_cset)) => {
            let cid = existing_cset.unwrap_or_else(|| format!("{}:default", id));
            (id, cid)
        }
        None => (
            format!("{}:{}", CRP_INSTANCE_NAME, folder_name),
            format!("{}:{}:default", CRP_INSTANCE_NAME, folder_name),
        ),
    };

    if has_feat && has_channel {
        tx.execute(
            "INSERT INTO instances (
                id, path, applied_content_set_id, install_stage,
                launcher_feature_version, update_channel, name, icon_path,
                created, modified, submitted_time_played, recent_time_played
            ) VALUES (?1, ?2, ?3, 'installed', 'none', 'release', ?4, NULL, ?5, ?5, 0, 0)
            ON CONFLICT(path) DO UPDATE SET
                name = excluded.name,
                install_stage = 'installed',
                applied_content_set_id = COALESCE(instances.applied_content_set_id, excluded.applied_content_set_id),
                modified = excluded.modified",
            params![inst_id, folder_name, cset_id, CRP_INSTANCE_NAME, now],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    } else if has_feat {
        tx.execute(
            "INSERT INTO instances (
                id, path, applied_content_set_id, install_stage,
                launcher_feature_version, name, icon_path,
                created, modified, submitted_time_played, recent_time_played
            ) VALUES (?1, ?2, ?3, 'installed', 'none', ?4, NULL, ?5, ?5, 0, 0)
            ON CONFLICT(path) DO UPDATE SET
                name = excluded.name,
                install_stage = 'installed',
                applied_content_set_id = COALESCE(instances.applied_content_set_id, excluded.applied_content_set_id),
                modified = excluded.modified",
            params![inst_id, folder_name, cset_id, CRP_INSTANCE_NAME, now],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    } else {
        tx.execute(
            "INSERT INTO instances (
                id, path, applied_content_set_id, install_stage, name, icon_path,
                created, modified, submitted_time_played, recent_time_played
            ) VALUES (?1, ?2, ?3, 'installed', ?4, NULL, ?5, ?5, 0, 0)
            ON CONFLICT(path) DO UPDATE SET
                name = excluded.name,
                install_stage = 'installed',
                applied_content_set_id = COALESCE(instances.applied_content_set_id, excluded.applied_content_set_id),
                modified = excluded.modified",
            params![inst_id, folder_name, cset_id, CRP_INSTANCE_NAME, now],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    }

    if has_csets {
        tx.execute(
            "INSERT INTO instance_content_sets (
                id, instance_id, name, source_kind, status,
                game_version, protocol_version, loader, loader_version,
                created, modified
            ) VALUES (?1, ?2, 'Default', 'local', 'available', ?3, NULL, 'fabric', ?4, ?5, ?5)
            ON CONFLICT(id) DO UPDATE SET
                status = 'available',
                game_version = excluded.game_version,
                loader = excluded.loader,
                loader_version = excluded.loader_version,
                modified = excluded.modified",
            params![cset_id, inst_id, TARGET_MC_VERSION, TARGET_FABRIC_LOADER, now],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    }

    if has_links {
        let link_exists: bool = tx
            .query_row(
                "SELECT 1 FROM instance_links WHERE instance_id = ?1 LIMIT 1",
                [&inst_id],
                |_| Ok(true),
            )
            .unwrap_or(false);
        if !link_exists {
            tx.execute(
                "INSERT INTO instance_links (
                    instance_id, link_kind,
                    modrinth_project_id, modrinth_version_id, server_project_id,
                    content_project_id, content_version_id,
                    hosting_server_id, hosting_instance_ids, hosting_active_instance_id,
                    shared_instance_id
                ) VALUES (?1, 'unmanaged', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
                [&inst_id],
            )
            .map_err(|e| map_sqlite_error(e, db_path))?;
        }
    }

    if has_overrides {
        let overrides = json!({
            "java_path": java_path,
            "extra_launch_args": extra_launch_args,
            "custom_env_vars": [],
            "memory": { "maximum": ram_mb },
            "force_fullscreen": null,
            "game_resolution": null,
            "hooks": {
                "pre_launch": "",
                "wrapper": "",
                "post_exit": ""
            }
        });
        let overrides_json = serde_json::to_string(&overrides).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO instance_launch_overrides (instance_id, overrides)
             VALUES (?1, jsonb(?2))
             ON CONFLICT(instance_id) DO UPDATE SET overrides = excluded.overrides",
            params![inst_id, overrides_json],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    }

    tx.commit().map_err(|e| map_sqlite_error(e, db_path))?;
    Ok(())
}

fn upsert_modrinth_profiles_schema(
    conn: &mut Connection,
    db_path: &Path,
    folder_name: &str,
    now: i64,
    java_path: Option<&str>,
    args_json: &str,
    ram_mb: u64,
) -> Result<(), String> {
    let cols = table_columns(conn, "profiles")?;
    let has_feat = cols.contains("launcher_feature_version");

    let tx = conn.transaction().map_err(|e| map_sqlite_error(e, db_path))?;
    if has_feat {
        tx.execute(
            "INSERT INTO profiles (
                path, install_stage, launcher_feature_version, name, icon_path,
                game_version, mod_loader, mod_loader_version, groups,
                created, modified, override_java_path, override_extra_launch_args,
                override_custom_env_vars, override_mc_memory_max
            ) VALUES (
                ?1, 'installed', 'none', ?2, NULL,
                ?3, 'fabric', ?4, jsonb('[]'),
                ?5, ?5, ?6, jsonb(?7),
                jsonb('[]'), ?8
            )
            ON CONFLICT(path) DO UPDATE SET
                install_stage = 'installed',
                name = excluded.name,
                game_version = excluded.game_version,
                mod_loader = excluded.mod_loader,
                mod_loader_version = excluded.mod_loader_version,
                modified = excluded.modified,
                override_java_path = COALESCE(excluded.override_java_path, profiles.override_java_path),
                override_extra_launch_args = excluded.override_extra_launch_args,
                override_mc_memory_max = excluded.override_mc_memory_max",
            params![
                folder_name,
                CRP_INSTANCE_NAME,
                TARGET_MC_VERSION,
                TARGET_FABRIC_LOADER,
                now,
                java_path,
                args_json,
                ram_mb
            ],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    } else {
        tx.execute(
            "INSERT INTO profiles (
                path, install_stage, name, icon_path,
                game_version, mod_loader, mod_loader_version, groups,
                created, modified, override_java_path, override_extra_launch_args,
                override_custom_env_vars, override_mc_memory_max
            ) VALUES (
                ?1, 'installed', ?2, NULL,
                ?3, 'fabric', ?4, jsonb('[]'),
                ?5, ?5, ?6, jsonb(?7),
                jsonb('[]'), ?8
            )
            ON CONFLICT(path) DO UPDATE SET
                install_stage = 'installed',
                name = excluded.name,
                game_version = excluded.game_version,
                mod_loader = excluded.mod_loader,
                mod_loader_version = excluded.mod_loader_version,
                modified = excluded.modified,
                override_java_path = COALESCE(excluded.override_java_path, profiles.override_java_path),
                override_extra_launch_args = excluded.override_extra_launch_args,
                override_mc_memory_max = excluded.override_mc_memory_max",
            params![
                folder_name,
                CRP_INSTANCE_NAME,
                TARGET_MC_VERSION,
                TARGET_FABRIC_LOADER,
                now,
                java_path,
                args_json,
                ram_mb
            ],
        )
        .map_err(|e| map_sqlite_error(e, db_path))?;
    }
    tx.commit().map_err(|e| map_sqlite_error(e, db_path))?;
    Ok(())
}

fn prism_instance_dir(game_dir: &Path) -> PathBuf {
    let tail = game_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if tail.eq_ignore_ascii_case(".minecraft") || tail.eq_ignore_ascii_case("minecraft") {
        if let Some(parent) = game_dir.parent() {
            return parent.to_path_buf();
        }
    }
    game_dir.to_path_buf()
}

fn register_prism_like_instance(
    kind: LauncherKind,
    game_dir: &Path,
    javaw_path: &Path,
    ram_mb: u64,
    jvm_args: &str,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, String> {
    let instance_dir = prism_instance_dir(game_dir);
    let dot_mc = instance_dir.join(".minecraft");
    fs::create_dir_all(dot_mc.join("mods")).map_err(|e| e.to_string())?;

    let mmc_pack_path = instance_dir.join("mmc-pack.json");
    if mmc_pack_path.exists() {
        backup_file_if_present(
            "prism_mmc_pack_json",
            "prism_mmc_pack",
            &mmc_pack_path,
            paths,
            backup_state,
        )?;
    }

    let mmc_pack = json!({
        "formatVersion": 1,
        "components": [
            {
                "cachedName": "Minecraft",
                "important": true,
                "uid": "net.minecraft",
                "version": TARGET_MC_VERSION
            },
            {
                "cachedName": "Intermediary Mappings",
                "cachedVolatile": true,
                "dependencyOnly": true,
                "uid": "net.fabricmc.intermediary",
                "version": TARGET_MC_VERSION
            },
            {
                "cachedName": "Fabric Loader",
                "uid": "net.fabricmc.fabric-loader",
                "version": TARGET_FABRIC_LOADER
            }
        ]
    });
    let mmc_formatted = serde_json::to_string_pretty(&mmc_pack).map_err(|e| e.to_string())?;
    write_file_atomic(&mmc_pack_path, &mmc_formatted)?;

    let cfg_path = instance_dir.join("instance.cfg");
    if cfg_path.exists() {
        backup_file_if_present(
            "prism_instance_cfg",
            "prism_instance_cfg",
            &cfg_path,
            paths,
            backup_state,
        )?;
    }

    let existing = fs::read_to_string(&cfg_path).unwrap_or_default();
    let xms_mb = (ram_mb / 2).clamp(256, ram_mb);
    let extra_args = strip_heap_flags(jvm_args);
    let mut updates: Vec<(&str, String)> = vec![
        ("InstanceType", "OneSix".into()),
        ("name", CRP_INSTANCE_NAME.into()),
        ("iconKey", "default".into()),
        ("OverrideMemory", "true".into()),
        ("MinMemAlloc", xms_mb.to_string()),
        ("MaxMemAlloc", ram_mb.to_string()),
        ("OverrideJavaArgs", "true".into()),
        ("JvmArgs", extra_args),
    ];
    if has_java_path(javaw_path) {
        let normalized_java = javaw_path.to_string_lossy().replace('\\', "/");
        updates.push(("OverrideJavaLocation", "true".into()));
        updates.push(("JavaPath", normalized_java));
    }

    let merged = merge_ini_lines(&existing, &updates);
    write_file_atomic(&cfg_path, &merged)?;

    Ok(format!(
        "Instanta '{}' (Fabric {} / MC {}) a fost inregistrata pentru {} in {}.",
        CRP_INSTANCE_NAME,
        TARGET_FABRIC_LOADER,
        TARGET_MC_VERSION,
        kind.display_name(),
        instance_dir.display()
    ))
}

fn merge_ini_lines(existing: &str, updates: &[(&str, String)]) -> String {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        if let Some((key, _)) = line.split_once('=') {
            let trimmed = key.trim();
            if let Some((k, v)) = updates.iter().find(|(k, _)| *k == trimmed) {
                lines.push(format!("{}={}", k, v));
                seen.insert(*k);
                continue;
            }
        }
        lines.push(line.to_string());
    }

    for (k, v) in updates {
        if !seen.contains(*k) {
            lines.push(format!("{}={}", k, v));
        }
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn java_home_from_javaw(javaw_path: &Path) -> Option<String> {
    if !has_java_path(javaw_path) {
        return None;
    }
    let parent = javaw_path.parent()?;
    if parent
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.eq_ignore_ascii_case("bin"))
        .unwrap_or(false)
    {
        if let Some(root) = parent.parent() {
            return Some(root.to_string_lossy().to_string());
        }
    }
    Some(javaw_path.to_string_lossy().to_string())
}

fn register_atlauncher_instance(
    game_dir: &Path,
    javaw_path: &Path,
    ram_mb: u64,
    jvm_args: &str,
    fabric_profile_json: Option<&Value>,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, String> {
    fs::create_dir_all(game_dir.join("mods")).map_err(|e| e.to_string())?;
    let inst_path = game_dir.join("instance.json");
    if inst_path.exists() {
        backup_file_if_present(
            "atlauncher_instance_json",
            "atlauncher_instance",
            &inst_path,
            paths,
            backup_state,
        )?;
    }

    let mut root: Value = if let Some(profile) = fabric_profile_json {
        profile.clone()
    } else if inst_path.exists() {
        fs::read_to_string(&inst_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .filter(|v: &Value| v.is_object())
            .unwrap_or_else(|| json!({ "id": TARGET_MC_VERSION, "type": "release" }))
    } else {
        json!({ "id": TARGET_MC_VERSION, "inheritsFrom": TARGET_MC_VERSION, "type": "release" })
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| "Format JSON invalid pentru ATLauncher instance.json.".to_string())?;
    obj.insert("id".into(), Value::String(TARGET_MC_VERSION.into()));

    let mut launcher = obj
        .get("launcher")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    launcher.insert("name".into(), Value::String(CRP_INSTANCE_NAME.into()));
    launcher.insert("pack".into(), Value::String("Minecraft".into()));
    launcher.insert("version".into(), Value::String(TARGET_MC_VERSION.into()));
    launcher.insert(
        "loaderVersion".into(),
        json!({
            "version": TARGET_FABRIC_LOADER,
            "type": "Fabric",
            "recommended": true
        }),
    );
    launcher.insert("maximumMemory".into(), Value::from(ram_mb));
    launcher.insert(
        "javaArguments".into(),
        Value::String(strip_heap_flags(jvm_args)),
    );
    if let Some(java_home) = java_home_from_javaw(javaw_path) {
        launcher.insert("javaPath".into(), Value::String(java_home));
    }
    launcher.insert("enableEditingMods".into(), Value::Bool(true));
    launcher.insert("isPlayable".into(), Value::Bool(true));
    launcher.insert("vanillaInstance".into(), Value::Bool(true));

    obj.insert("launcher".into(), Value::Object(launcher));

    let formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    write_file_atomic(&inst_path, &formatted)?;

    Ok(format!(
        "Instanta '{}' (Fabric {} / MC {}) a fost inregistrata in ATLauncher ({}).",
        CRP_INSTANCE_NAME,
        TARGET_FABRIC_LOADER,
        TARGET_MC_VERSION,
        inst_path.display()
    ))
}

fn register_curseforge_instance(
    game_dir: &Path,
    ram_mb: u64,
    jvm_args: &str,
    paths: &AppPaths,
    backup_state: &mut BackupState,
) -> Result<String, String> {
    fs::create_dir_all(game_dir.join("mods")).map_err(|e| e.to_string())?;
    let inst_path = game_dir.join("minecraftinstance.json");
    if inst_path.exists() {
        backup_file_if_present(
            "curseforge_instance_json",
            "curseforge_instance",
            &inst_path,
            paths,
            backup_state,
        )?;
    }

    let mut root: Value = if inst_path.exists() {
        fs::read_to_string(&inst_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .filter(|v: &Value| v.is_object())
            .unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| "Format JSON invalid pentru CurseForge minecraftinstance.json.".to_string())?;
    obj.insert("name".into(), Value::String(CRP_INSTANCE_NAME.into()));
    obj.insert("nameOnDisk".into(), Value::String(CRP_INSTANCE_NAME.into()));
    obj.insert("gameVersion".into(), Value::String(TARGET_MC_VERSION.into()));
    obj.insert(
        "baseModLoader".into(),
        json!({
            "name": format!("fabric-{}-{}", TARGET_FABRIC_LOADER, TARGET_MC_VERSION),
            "forgeVersion": TARGET_FABRIC_LOADER,
            "minecraftVersion": TARGET_MC_VERSION,
            "type": 4
        }),
    );
    obj.insert("allocatedMemory".into(), Value::from(ram_mb));
    obj.insert(
        "javaArgsOverride".into(),
        Value::String(strip_heap_flags(jvm_args)),
    );
    obj.insert("isMemoryOverride".into(), Value::Bool(true));
    obj.insert(
        "manifestType".into(),
        Value::String("minecraftModpack".into()),
    );
    obj.insert("manifestVersion".into(), Value::from(1));
    if !obj.contains_key("installedAddons") {
        obj.insert("installedAddons".into(), json!([]));
    }

    let formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    write_file_atomic(&inst_path, &formatted)?;

    Ok(format!(
        "Instanta '{}' (Fabric {} / MC {}) a fost inregistrata in CurseForge ({}).",
        CRP_INSTANCE_NAME,
        TARGET_FABRIC_LOADER,
        TARGET_MC_VERSION,
        inst_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn strip_heap_flags_removes_only_xmx_and_xms() {
        let raw = "-Xms256M -Xmx4096M -XX:+UseG1GC -XX:+UseCompactObjectHeaders";
        assert_eq!(
            strip_heap_flags(raw),
            "-XX:+UseG1GC -XX:+UseCompactObjectHeaders"
        );
    }

    #[test]
    fn official_profile_creates_crpoptimizer_and_removes_legacy_entry() {
        let dir = tempdir().unwrap();
        let mc_dir = dir.path().join(".minecraft");
        fs::create_dir_all(&mc_dir).unwrap();
        fs::write(
            mc_dir.join("launcher_profiles.json"),
            r#"{"profiles":{"latest-release":{"name":"Latest"},"cartier-rp-26.3":{"name":"Old"}}}"#,
        )
        .unwrap();

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();
        let fabric_json = json!({
            "id": "fabric-loader-0.20.1-26.3",
            "inheritsFrom": "26.3",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient"
        });
        let javaw = paths.temurin_25_dir().join("bin/javaw.exe");

        register_crpoptimizer_instance(
            LauncherKind::Official,
            &mc_dir,
            &javaw,
            4096,
            "-Xms2048M -Xmx4096M -XX:+UseG1GC",
            Some(&fabric_json),
            &paths,
            &mut state,
        )
        .unwrap();

        let version_json: Value = serde_json::from_str(
            &fs::read_to_string(mc_dir.join("versions/crpoptimizer/crpoptimizer.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(version_json["id"], "crpoptimizer");

        let profiles: Value =
            serde_json::from_str(&fs::read_to_string(mc_dir.join("launcher_profiles.json")).unwrap())
                .unwrap();
        assert!(profiles["profiles"]["cartier-rp-26.3"].is_null());
        assert_eq!(profiles["profiles"]["crpoptimizer"]["name"], "crpoptimizer");
        assert_eq!(
            profiles["profiles"]["crpoptimizer"]["lastVersionId"],
            "crpoptimizer"
        );
        assert!(profiles["profiles"]["latest-release"].is_object());
    }

    #[test]
    fn modrinth_classic_profiles_schema_upserts_idempotently() {
        let dir = tempdir().unwrap();
        let modrinth_root = dir.path().join("ModrinthApp");
        let game_dir = modrinth_root.join("profiles/crpoptimizer");
        fs::create_dir_all(&modrinth_root).unwrap();
        let db_path = modrinth_root.join("app.db");

        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE profiles (
                path TEXT NOT NULL,
                install_stage TEXT NOT NULL,
                launcher_feature_version TEXT NOT NULL DEFAULT 'none',
                name TEXT NOT NULL,
                icon_path TEXT NULL,
                game_version TEXT NOT NULL,
                mod_loader TEXT NOT NULL,
                mod_loader_version TEXT NULL,
                groups JSONB NOT NULL,
                linked_project_id TEXT NULL,
                linked_version_id TEXT NULL,
                locked INTEGER NULL,
                created INTEGER NOT NULL,
                modified INTEGER NOT NULL,
                last_played INTEGER NULL,
                submitted_time_played INTEGER NOT NULL DEFAULT 0,
                recent_time_played INTEGER NOT NULL DEFAULT 0,
                override_java_path TEXT NULL,
                override_extra_launch_args JSONB NOT NULL,
                override_custom_env_vars JSONB NOT NULL,
                override_mc_memory_max INTEGER NULL,
                override_mc_force_fullscreen INTEGER NULL,
                override_mc_game_resolution_x INTEGER NULL,
                override_mc_game_resolution_y INTEGER NULL,
                override_hook_pre_launch TEXT NULL,
                override_hook_wrapper TEXT NULL,
                override_hook_post_exit TEXT NULL,
                PRIMARY KEY (path)
            );",
        )
        .unwrap();
        drop(conn);

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();
        let javaw = paths.temurin_25_dir().join("bin/javaw.exe");

        for _ in 0..2 {
            register_crpoptimizer_instance(
                LauncherKind::ModrinthApp,
                &game_dir,
                &javaw,
                6144,
                "-Xms3072M -Xmx6144M -XX:+UseG1GC -XX:+UseCompactObjectHeaders",
                None,
                &paths,
                &mut state,
            )
            .unwrap();
        }

        let conn = Connection::open(&db_path).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        let (name, gv, loader, lv, mem, args_raw): (String, String, String, String, i64, String) =
            conn.query_row(
                "SELECT name, game_version, mod_loader, mod_loader_version, override_mc_memory_max, json(override_extra_launch_args) FROM profiles WHERE path = 'crpoptimizer'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(name, "crpoptimizer");
        assert_eq!(gv, "26.3");
        assert_eq!(loader, "fabric");
        assert_eq!(lv, "0.20.1");
        assert_eq!(mem, 6144);
        assert!(args_raw.contains("-XX:+UseG1GC"));
        assert!(!args_raw.contains("-Xmx"));
        assert!(!args_raw.contains("-Xms"));
    }

    #[test]
    fn modrinth_modern_instances_schema_upserts_all_tables() {
        let dir = tempdir().unwrap();
        let modrinth_root = dir.path().join("ModrinthApp");
        let game_dir = modrinth_root.join("profiles/crpoptimizer");
        fs::create_dir_all(&modrinth_root).unwrap();
        let db_path = modrinth_root.join("app.db");

        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE instances (
                id TEXT NOT NULL,
                path TEXT NOT NULL,
                applied_content_set_id TEXT NULL,
                install_stage TEXT NOT NULL,
                launcher_feature_version TEXT NOT NULL,
                update_channel TEXT NOT NULL DEFAULT 'release',
                name TEXT NOT NULL,
                icon_path TEXT NULL,
                created INTEGER NOT NULL,
                modified INTEGER NOT NULL,
                last_played INTEGER NULL,
                submitted_time_played INTEGER NOT NULL DEFAULT 0,
                recent_time_played INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (id),
                UNIQUE (path)
            );
            CREATE TABLE instance_content_sets (
                id TEXT NOT NULL,
                instance_id TEXT NOT NULL,
                name TEXT NOT NULL,
                source_kind TEXT NOT NULL,
                status TEXT NOT NULL,
                game_version TEXT NOT NULL,
                protocol_version INTEGER NULL,
                loader TEXT NOT NULL,
                loader_version TEXT NULL,
                created INTEGER NOT NULL,
                modified INTEGER NOT NULL,
                PRIMARY KEY (id),
                FOREIGN KEY (instance_id) REFERENCES instances(id) ON DELETE CASCADE
            );
            CREATE TABLE instance_links (
                instance_id TEXT NOT NULL,
                link_kind TEXT NOT NULL,
                modrinth_project_id TEXT NULL,
                modrinth_version_id TEXT NULL,
                server_project_id TEXT NULL,
                content_project_id TEXT NULL,
                content_version_id TEXT NULL,
                hosting_server_id TEXT NULL,
                hosting_instance_ids TEXT NULL,
                hosting_active_instance_id TEXT NULL,
                shared_instance_id TEXT NULL,
                FOREIGN KEY (instance_id) REFERENCES instances(id) ON DELETE CASCADE
            );
            CREATE TABLE instance_launch_overrides (
                instance_id TEXT NOT NULL,
                overrides JSONB NOT NULL,
                PRIMARY KEY (instance_id),
                FOREIGN KEY (instance_id) REFERENCES instances(id) ON DELETE CASCADE
            );",
        )
        .unwrap();
        drop(conn);

        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();
        let javaw = paths.temurin_25_dir().join("bin/javaw.exe");

        for _ in 0..2 {
            register_crpoptimizer_instance(
                LauncherKind::ModrinthApp,
                &game_dir,
                &javaw,
                4096,
                "-Xms2048M -Xmx4096M -XX:+UseG1GC",
                None,
                &paths,
                &mut state,
            )
            .unwrap();
        }

        let conn = Connection::open(&db_path).unwrap();
        let (inst_id, name, path): (String, String, String) = conn
            .query_row("SELECT id, name, path FROM instances", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(name, "crpoptimizer");
        assert_eq!(path, "crpoptimizer");

        let (src, status, gv, loader, lv): (String, String, String, String, String) = conn
            .query_row(
                "SELECT source_kind, status, game_version, loader, loader_version FROM instance_content_sets WHERE instance_id = ?1",
                [&inst_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(src, "local");
        assert_eq!(status, "available");
        assert_eq!(gv, "26.3");
        assert_eq!(loader, "fabric");
        assert_eq!(lv, "0.20.1");

        let link_kind: String = conn
            .query_row(
                "SELECT link_kind FROM instance_links WHERE instance_id = ?1",
                [&inst_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(link_kind, "unmanaged");

        let ov_raw: String = conn
            .query_row(
                "SELECT json(overrides) FROM instance_launch_overrides WHERE instance_id = ?1",
                [&inst_id],
                |r| r.get(0),
            )
            .unwrap();
        let ov: Value = serde_json::from_str(&ov_raw).unwrap();
        assert_eq!(ov["memory"]["maximum"], 4096);
        assert!(ov["extra_launch_args"].to_string().contains("-XX:+UseG1GC"));
        assert!(!ov["extra_launch_args"].to_string().contains("-Xmx"));
    }

    #[test]
    fn prism_atlauncher_and_curseforge_instances_write_valid_metadata() {
        let dir = tempdir().unwrap();
        let paths = AppPaths::from_root(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let mut state = BackupState::default();
        let javaw = paths.temurin_25_dir().join("bin/javaw.exe");

        // Prism Launcher
        let prism_mc = dir.path().join("PrismLauncher/instances/crpoptimizer/.minecraft");
        register_crpoptimizer_instance(
            LauncherKind::PrismLauncher,
            &prism_mc,
            &javaw,
            4096,
            "-Xms2048M -Xmx4096M -XX:+UseG1GC",
            None,
            &paths,
            &mut state,
        )
        .unwrap();
        let prism_root = prism_mc.parent().unwrap();
        let cfg = fs::read_to_string(prism_root.join("instance.cfg")).unwrap();
        assert!(cfg.contains("name=crpoptimizer"));
        assert!(cfg.contains("MinMemAlloc=2048"));
        assert!(cfg.contains("MaxMemAlloc=4096"));
        assert!(cfg.contains("JvmArgs=-XX:+UseG1GC"));
        assert!(!cfg.contains("-Xmx"));
        let mmc: Value =
            serde_json::from_str(&fs::read_to_string(prism_root.join("mmc-pack.json")).unwrap())
                .unwrap();
        assert_eq!(mmc["components"][0]["version"], "26.3");
        assert_eq!(mmc["components"][2]["uid"], "net.fabricmc.fabric-loader");
        assert_eq!(mmc["components"][2]["version"], "0.20.1");

        // ATLauncher
        let at_dir = dir.path().join("ATLauncher/instances/crpoptimizer");
        register_crpoptimizer_instance(
            LauncherKind::ATLauncher,
            &at_dir,
            &javaw,
            4096,
            "-Xms2048M -Xmx4096M -XX:+UseG1GC",
            None,
            &paths,
            &mut state,
        )
        .unwrap();
        let at_json: Value =
            serde_json::from_str(&fs::read_to_string(at_dir.join("instance.json")).unwrap())
                .unwrap();
        assert_eq!(at_json["launcher"]["name"], "crpoptimizer");
        assert_eq!(at_json["launcher"]["loaderVersion"]["type"], "Fabric");
        assert_eq!(at_json["launcher"]["loaderVersion"]["version"], "0.20.1");
        assert_eq!(at_json["launcher"]["javaArguments"], "-XX:+UseG1GC");

        // CurseForge
        let cf_dir = dir.path().join("curseforge/minecraft/Instances/crpoptimizer");
        register_crpoptimizer_instance(
            LauncherKind::CurseForge,
            &cf_dir,
            &javaw,
            4096,
            "-Xms2048M -Xmx4096M -XX:+UseG1GC",
            None,
            &paths,
            &mut state,
        )
        .unwrap();
        let cf_json: Value =
            serde_json::from_str(&fs::read_to_string(cf_dir.join("minecraftinstance.json")).unwrap())
                .unwrap();
        assert_eq!(cf_json["name"], "crpoptimizer");
        assert_eq!(cf_json["nameOnDisk"], "crpoptimizer");
        assert_eq!(cf_json["gameVersion"], "26.3");
        assert_eq!(cf_json["baseModLoader"]["type"], 4);
    }
}
