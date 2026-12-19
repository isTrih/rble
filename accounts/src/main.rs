#![forbid(unsafe_code)]
mod czdb;
use axum::http::{HeaderValue, Uri};
use axum_server::{Handle, tls_rustls::RustlsConfig};
use rble_accounts::{Error, Result, Seed, Service, Startup, router_with_admin, voice};
use std::{
    env, fs,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::signal::unix::{SignalKind, signal};

fn dir(name: &str, default: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| default.into())
}
fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.permissions().mode() & 0o077 != 0 {
        return Err(Error::bad("directory_not_private"));
    }
    Ok(())
}
fn seed() -> Result<Option<Seed>> {
    let code = match (
        env::var_os("RBLE_INVITE_CODE_FILE").filter(|s| !s.is_empty()),
        env::var("RBLE_INVITE_CODE").ok(),
    ) {
        (Some(_), Some(_)) => return Err(Error::bad("ambiguous_invite_source")),
        (None, None) => return Ok(None),
        (Some(file), None) => {
            let meta = fs::symlink_metadata(&file)?;
            if !meta.is_file() || meta.len() > 256 || meta.permissions().mode() & 0o077 != 0 {
                return Err(Error::bad("unsafe_invite_file"));
            }
            fs::read_to_string(file)?.trim().into()
        }
        (None, Some(code)) => code,
    };
    let number = |key: &str, default: u32| {
        env::var(key).map_or(Ok(default), |s| {
            s.parse().map_err(|_| Error::bad("invalid_seed"))
        })
    };
    Ok(Some(Seed {
        code,
        uses: number("RBLE_INVITE_USES", 1)?,
        hours: number("RBLE_INVITE_HOURS", 168)?,
    }))
}
fn origins() -> Result<Vec<HeaderValue>> {
    env::var("RBLE_CORS_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(https_origin)
        .collect()
}
fn https_origin(s: &str) -> Result<HeaderValue> {
    let err = || Error::bad("invalid_cors_origin");
    let uri = s.parse::<Uri>().map_err(|_| err())?;
    if uri.scheme_str() != Some("https")
        || uri.host().is_none()
        || s.contains(['@', '*', '?', '#'])
        || s[8..].contains('/')
    {
        return Err(err());
    }
    HeaderValue::from_str(s).map_err(|_| err())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Rble accounts failed ({})", e.code);
            std::process::ExitCode::FAILURE
        }
    }
}
async fn run() -> Result<()> {
    if env::args().nth(1).as_deref() == Some("check-czdb") {
        let db = czdb::open()?;
        println!("CZ88 IPv4 and IPv6 databases verified ({})", db.version());
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("update-czdb") {
        let args = env::args().skip(2).collect::<Vec<_>>();
        let action = match args.as_slice() {
            [] => czdb::Action::Scheduled,
            [arg] if arg == "--force" => czdb::Action::Force,
            [arg, path] if arg == "--archive" => czdb::Action::Archive(path.into(), None),
            [arg, path, version] if arg == "--archive" => {
                czdb::Action::Archive(path.into(), Some(version.clone()))
            }
            _ => return Err(Error::bad("invalid_update_arguments")),
        };
        let result = tokio::task::spawn_blocking(move || {
            let active = czdb::open().ok().map(|db| db.version().to_owned());
            czdb::update(active, action)
        })
        .await
        .map_err(|_| Error::INTERNAL)??;
        println!("{}", result.message);
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("check") {
        return voice::check(&dir("RBLE_AUTH_SOCKET", "/run/rble/auth.sock")).await;
    }
    let mode = match env::args().nth(1).as_deref() {
        Some("init") => Startup::Initialize,
        Some("import-legacy") => Startup::ImportLegacy,
        Some("serve") | None => Startup::Existing,
        _ => return Err(Error::bad("expected_init_import-legacy_or_serve")),
    };
    let data = dir("RBLE_ACCOUNT_DIR", "/accounts");
    let private = dir("RBLE_PRIVATE_DIR", "/private");
    private_dir(&data)?;
    private_dir(&private)?;
    let service = Service::open(&data.join("registry.sqlite"), &private, mode, seed()?)?;
    if mode != Startup::Existing {
        println!("Registry verified. Use the private bootstrap file if created.");
        return Ok(());
    }
    let unmetered = match env::var("RBLE_UNMETERED_MEMBERS").as_deref() {
        Err(env::VarError::NotPresent) | Ok("0" | "") => false,
        Ok("1") => true,
        _ => return Err(Error::bad("invalid_member_policy")),
    };
    let service = service
        .with_unmetered_members(unmetered)
        .with_media(rble_accounts::Storage::from_env()?);
    if service.media_enabled() {
        let media = service.clone();
        tokio::spawn(async move { media.clean_media().await });
    }
    if env::var_os("CZDB_DIR").is_some_and(|s| !s.is_empty()) {
        match tokio::task::spawn_blocking(czdb::open).await {
            Ok(Ok(db)) => service.set_region_db(db)?,
            _ => eprintln!("CZ88 offline data unavailable. Region reporting disabled."),
        }
        if czdb::enabled() {
            tokio::spawn(czdb::schedule(service.clone()));
        }
        let lookup = service.clone();
        let mut reload = signal(SignalKind::user_defined1())?;
        tokio::spawn(async move {
            while reload.recv().await.is_some() {
                match tokio::task::spawn_blocking(czdb::open).await {
                    Ok(Ok(db)) => {
                        if lookup.set_region_db(db).is_ok() {
                            println!("CZ88 IPv4 and IPv6 reloaded.");
                        }
                    }
                    _ => eprintln!("CZ88 reload rejected. Previous data retained."),
                }
            }
        });
    }
    let host = env::var("RBLE_ACCOUNT_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = env::var("RBLE_ACCOUNT_PORT").unwrap_or_else(|_| "64739".into());
    let addr = SocketAddr::new(
        host.parse().map_err(|_| Error::bad("invalid_host"))?,
        port.parse().map_err(|_| Error::bad("invalid_port"))?,
    );
    let allow_plain = env::var("RBLE_LOCAL_HTTP").as_deref() == Ok("1");
    if allow_plain && !addr.ip().is_loopback() {
        return Err(Error::bad("tls_required"));
    }
    let console = env::var("RBLE_ADMIN_ORIGIN")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|v| https_origin(&v))
        .transpose()?;
    if console.is_some() && allow_plain {
        return Err(Error::bad("console_requires_tls"));
    }
    let app = router_with_admin(service.clone(), origins()?, console)
        .into_make_service_with_connect_info::<SocketAddr>();
    let socket = dir("RBLE_AUTH_SOCKET", "/run/rble/auth.sock");
    private_dir(socket.parent().ok_or(Error::bad("invalid_socket"))?)?;
    let listener = voice::bind(&socket).await?;
    tokio::spawn(service.clone().run_extensions());
    let handle = Handle::new();
    let stop = handle.clone();
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::spawn(async move {
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=terminate.recv()=>{}}
        stop.graceful_shutdown(Some(Duration::from_secs(10)));
    });
    let cleanup = service.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            interval.tick().await;
            if cleanup.cleanup().await.is_err() {
                eprintln!("Registry cleanup deferred");
            }
        }
    });
    let http = async move {
        if allow_plain {
            axum_server::bind(addr).handle(handle).serve(app).await?;
        } else {
            let cert = private.join("cert.pem");
            let key = private.join("key.pem");
            let tls = RustlsConfig::from_pem_file(&cert, &key).await?;
            let reload = tls.clone();
            let mut hup = signal(SignalKind::hangup())?;
            tokio::spawn(async move {
                while hup.recv().await.is_some() {
                    if reload.reload_from_pem_file(&cert, &key).await.is_err() {
                        eprintln!("TLS reload rejected")
                    } else {
                        println!("TLS certificate reloaded")
                    }
                }
            });
            axum_server::bind_rustls(addr, tls)
                .handle(handle)
                .serve(app)
                .await?;
        }
        Ok(())
    };
    tokio::select! { r=http=>r, r=voice::serve(service,listener)=>r }
}
