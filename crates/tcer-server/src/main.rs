//! TCER Team Server binary entrypoint & `manage` admin CLI.
//!
//! Usage:
//!   tcer-server                                     # run HTTP daemon
//!   tcer-server manage adduser <username> <pwd>     # create local password user
//!   tcer-server manage passwd  <username> <pwd>     # reset user password
//!   tcer-server manage listusers                    # list users
//!   tcer-server manage setroles <username> [role..] # assign Concept Alignment RBAC roles

use std::net::SocketAddr;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use tcer_server::concepts::rbac;
use tcer_server::config::ServerConfig;
use tcer_server::db::Db;
use tcer_server::{ServerState, build_router, feishu};

#[derive(Parser, Debug)]
#[command(name = "tcer-server", version, about = "TCER 团队计量与概念对齐服务端")]
struct Cli {
    #[command(subcommand)]
    command: Option<TopCommand>,
}

#[derive(Subcommand, Debug)]
enum TopCommand {
    /// 用户与概念模块角色管理 CLI（对齐原 `server/backend/manage.py`）
    Manage {
        #[command(subcommand)]
        action: ManageAction,
    },
}

#[derive(Subcommand, Debug)]
enum ManageAction {
    /// 新建账密用户
    Adduser {
        username: String,
        password: String,
    },
    /// 重置既有用户密码
    Passwd {
        username: String,
        password: String,
    },
    /// 列出全部账密用户
    Listusers,
    /// 设置概念对齐模块角色（空列表=仅普通成员；可选 concept_owner reviewer manager admin）
    Setroles {
        username: String,
        roles: Vec<String>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = ServerConfig::from_env();

    if let Some(TopCommand::Manage { action }) = cli.command {
        return run_manage(&cfg, action);
    }

    if let Err(e) = run_server(cfg).await {
        eprintln!("[tcer-server] 致命错误：{e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_manage(cfg: &ServerConfig, action: ManageAction) -> ExitCode {
    let db = Db::new(cfg.db_path.clone());
    if let Err(e) = db.init_db() {
        eprintln!("初始化数据库失败：{e}");
        return ExitCode::FAILURE;
    }
    match action {
        ManageAction::Adduser { username, password } => match db.create_user(&username, &password) {
            Ok(true) => {
                println!("created");
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("username already exists");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        ManageAction::Passwd { username, password } => match db.set_password(&username, &password) {
            Ok(true) => {
                println!("password updated");
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("no such user");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        ManageAction::Listusers => match db.list_users() {
            Ok(users) => {
                for (u, created_at) in users {
                    println!("{u}\t{created_at}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        ManageAction::Setroles { username, roles } => match rbac::set_roles(&db, &username, &roles)
        {
            Ok(()) => {
                let assigned: Vec<String> =
                    rbac::roles_of(&db, Some(&username)).into_iter().collect();
                println!("{username}: {}", assigned.join(", "));
                ExitCode::SUCCESS
            }
            Err(e) => {
                println!("{e}");
                ExitCode::FAILURE
            }
        },
    }
}

async fn run_server(cfg: ServerConfig) -> anyhow::Result<()> {
    let state = ServerState::new(cfg);
    state.db.init_db()?;

    // Bootstrap default admin/admin account on an empty DB (first-run)
    if state.db.user_count()? == 0 {
        state.db.create_user("admin", "admin")?;
        // Re-run init_db so empty user_role grants ('admin', 'admin') automatically
        state.db.init_db()?;
        eprintln!("[tcer-server] created default user admin/admin — change it!");
    }

    if !state.cfg.admin_list.is_empty() {
        match rbac::seed_admins_from_str(&state.db, &state.cfg.admin_list) {
            Ok(seeded) if !seeded.is_empty() => {
                eprintln!(
                    "[tcer-server] concept admins from env: {}",
                    seeded.join(", ")
                );
            }
            Ok(_) => {}
            Err(e) => eprintln!("[tcer-server] TCER_ADMIN 处理失败：{e}"),
        }
    }

    let addr_str = format!("{}:{}", state.cfg.host, state.cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr_str).await?;
    let local_addr = listener.local_addr()?;

    eprintln!("[tcer-server] serving on http://{local_addr}");
    eprintln!(
        "[tcer-server] login mode={} password={} feishu={}",
        feishu::login_mode(&state.cfg),
        feishu::password_enabled(&state.cfg),
        feishu::feishu_login_enabled(&state.cfg)
    );
    if feishu::login_mode(&state.cfg) == "feishu" && !feishu::enabled(&state.cfg) {
        eprintln!(
            "[tcer-server] 警告：TCER_LOGIN_MODE=feishu 但未配置 TCER_FEISHU_APP_ID/APP_SECRET，暂回退账密登录"
        );
    }

    let app = build_router(state);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
