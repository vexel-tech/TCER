//! Minimal RBAC & owner-only personal view grants (`concepts/rbac.py`).
//!
//! Enforces Redline R2: `can_view_personal` allows ONLY the owner themselves or an
//! explicit `person_grant` grantee — `admin` and `manager` roles NEVER bypass R2.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::params;
use serde_json::{Value, json};

use crate::auth::now_epoch_s;
use crate::db::{Db, feishu_username};

pub const ROLE_SPECS: &[(&str, &str)] = &[
    ("member", "成员"),
    ("concept_owner", "概念负责人"),
    ("reviewer", "评审"),
    ("manager", "管理者"),
    ("admin", "系统管理员"),
];

pub fn role_label(role: &str) -> Option<&'static str> {
    ROLE_SPECS
        .iter()
        .find(|(k, _)| *k == role)
        .map(|(_, v)| *v)
}

pub fn role_labels_json() -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in ROLE_SPECS {
        m.insert((*k).to_string(), json!(*v));
    }
    Value::Object(m)
}

pub fn seed_admins_from_str(db: &Db, raw: &str) -> rusqlite::Result<Vec<String>> {
    let mut names = Vec::new();
    let normalized = raw.replace(['，', ';'], ",");
    for part in normalized.split(',') {
        let x = part.trim();
        if x.is_empty() {
            continue;
        }
        if x.starts_with("ou_") {
            names.push(feishu_username(x));
        } else {
            names.push(x.to_string());
        }
    }
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let conn = db.connect()?;
    for n in &names {
        conn.execute(
            "INSERT OR IGNORE INTO user_role(username, role) VALUES(?1, 'admin')",
            params![n],
        )?;
    }
    Ok(names)
}

pub fn roles_of(db: &Db, username: Option<&str>) -> BTreeSet<String> {
    let Some(u) = username.filter(|s| !s.is_empty()) else {
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    out.insert("member".to_string());
    let Ok(conn) = db.connect() else {
        return out;
    };
    let Ok(mut stmt) = conn.prepare("SELECT role FROM user_role WHERE username=?1") else {
        return out;
    };
    if let Ok(rows) = stmt.query_map(params![u], |r| r.get::<_, String>(0)) {
        for r in rows.flatten() {
            out.insert(r);
        }
    }
    out
}

pub fn has_role(db: &Db, username: Option<&str>, role: &str) -> bool {
    roles_of(db, username).contains(role)
}

pub fn set_roles(db: &Db, username: &str, roles: &[String]) -> Result<(), String> {
    let bad: Vec<&str> = roles
        .iter()
        .map(String::as_str)
        .filter(|r| role_label(r).is_none())
        .collect();
    if !bad.is_empty() {
        return Err(format!("未知角色：{}", bad.join(", ")));
    }
    let conn = db.connect().map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM user_role WHERE username=?1", params![username])
        .map_err(|e| e.to_string())?;
    for r in roles {
        if r != "member" {
            conn.execute(
                "INSERT OR IGNORE INTO user_role(username, role) VALUES(?1, ?2)",
                params![username, r],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn list_role_assignments(db: &Db) -> rusqlite::Result<Vec<Value>> {
    let conn = db.connect()?;
    let mut users: Vec<String> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT username FROM users ORDER BY username")?;
        for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
            users.push(r?);
        }
    }
    {
        let mut stmt = conn.prepare("SELECT open_id FROM feishu_users ORDER BY name")?;
        for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
            users.push(feishu_username(&r?));
        }
    }

    let mut by_user: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    {
        let mut stmt = conn.prepare("SELECT username, role FROM user_role")?;
        for r in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (u, role) = r?;
            by_user.entry(u).or_default().insert(role);
        }
    }

    let names = db.feishu_name_map()?;
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    for u in users.into_iter().chain(by_user.keys().cloned()) {
        if seen.insert(u.clone()) {
            ordered.push(u);
        }
    }

    let mut out = Vec::with_capacity(ordered.len());
    for u in ordered {
        let disp = if let Some(oid) = u.strip_prefix("feishu:") {
            names.get(oid).cloned().unwrap_or_else(|| u.clone())
        } else {
            u.clone()
        };
        let roles: Vec<String> = by_user
            .remove(&u)
            .unwrap_or_default()
            .into_iter()
            .collect();
        out.push(json!({
            "username": u,
            "display": disp,
            "roles": roles,
        }));
    }
    Ok(out)
}

pub fn grant(db: &Db, owner: &str, grantee: &str) -> Result<(), String> {
    let g = grantee.trim();
    if g.is_empty() || g == owner {
        return Err("被授权账号无效".to_string());
    }
    let conn = db.connect().map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT OR IGNORE INTO person_grant(owner, grantee, created_at) VALUES(?1, ?2, ?3)",
        params![owner, g, now_epoch_s()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn revoke(db: &Db, owner: &str, grantee: &str) -> Result<(), String> {
    let conn = db.connect().map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM person_grant WHERE owner=?1 AND grantee=?2",
        params![owner, grantee.trim()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn grants_of(db: &Db, owner: &str) -> Vec<String> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT grantee FROM person_grant WHERE owner=?1 ORDER BY created_at")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![owner], |r| r.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub fn granted_to(db: &Db, grantee: &str) -> Vec<String> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT owner FROM person_grant WHERE grantee=?1 ORDER BY created_at")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![grantee], |r| r.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

/// Redline R2 sole authorization gate for personal view.
pub fn can_view_personal(db: &Db, viewer: Option<&str>, subject: &str) -> bool {
    let Some(v) = viewer.filter(|s| !s.is_empty()) else {
        return false;
    };
    if v == subject {
        return true;
    }
    let profs = crate::concepts::profile::all_profiles(db);
    let subject_persons = crate::concepts::profile::persons_of_user(db, subject);
    let opted_out = profs.get(subject).is_some_and(|p| p.personal_opt_out)
        || subject_persons
            .iter()
            .any(|p| profs.get(p).is_some_and(|prof| prof.personal_opt_out))
        || profs
            .values()
            .any(|prof| prof.username.as_deref() == Some(subject) && prof.personal_opt_out);
    if opted_out {
        return false;
    }
    granted_to(db, v).iter().any(|owner| owner == subject)
}
