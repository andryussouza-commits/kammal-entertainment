use crate::models::{InstalledApp, ResolvedApp};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USER_AGENT: &str = concat!("KammalEntertainment/", env!("CARGO_PKG_VERSION"));

fn download_to_file(
    url_or_path: &str,
    dest: &Path,
    on_progress: &dyn Fn(u64, Option<u64>),
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Erro ao criar diretório {}: {e}", parent.display()))?;
    }

    let trimmed = url_or_path.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .user_agent(USER_AGENT)
            .build();

        let resp = agent
            .get(trimmed)
            .call()
            .map_err(|e| format!("Falha no download ({trimmed}): {e}"))?;

        let total = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok());

        let mut reader = resp.into_reader();
        let mut out = File::create(dest)
            .map_err(|e| format!("Erro ao criar arquivo {}: {e}", dest.display()))?;

        let mut buf = [0u8; 64 * 1024];
        let mut downloaded = 0u64;
        on_progress(0, total);

        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Erro durante o download: {e}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("Erro ao gravar download em disco: {e}"))?;
            downloaded += n as u64;
            on_progress(downloaded, total);
        }
        out.flush()
            .map_err(|e| format!("Erro ao finalizar arquivo gravado: {e}"))?;
        Ok(())
    } else {
        let src_str = trimmed.strip_prefix("file:///").unwrap_or(trimmed);
        let src = Path::new(src_str);
        let meta = fs::metadata(src)
            .map_err(|e| format!("Arquivo local não encontrado ({}): {e}", src.display()))?;
        on_progress(0, Some(meta.len()));
        fs::copy(src, dest).map_err(|e| format!("Erro ao copiar {}: {e}", src.display()))?;
        on_progress(meta.len(), Some(meta.len()));
        Ok(())
    }
}

fn filename_from_url(url: &str, fallback: &str) -> String {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    clean
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn extract_zip_safe(zip_path: &Path, target_dir: &Path) -> Result<(), String> {
    let file = File::open(zip_path)
        .map_err(|e| format!("Erro ao abrir .zip ({}): {e}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Arquivo .zip inválido ou corrompido: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Erro ao ler entrada #{i} do zip: {e}"))?;

        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = target_dir.join(&rel_path);

        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Erro ao criar pasta {}: {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Erro ao criar pasta {}: {e}", parent.display()))?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("Erro ao extrair {}: {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("Erro ao gravar {}: {e}", out_path.display()))?;
        }
    }

    Ok(())
}

fn find_executable_in_dir(dir: &Path, preferred: Option<&str>) -> Option<PathBuf> {
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        let direct = dir.join(pref);
        if direct.is_file() {
            return Some(direct);
        }
        // Também busca recursivamente pelo nome do arquivo se o zip tiver uma pasta raiz.
        if let Some(found) = find_file_recursive(dir, &|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(pref))
                .unwrap_or(false)
        }) {
            return Some(found);
        }
    }

    for ext in ["exe", "bat", "cmd", "py", "ps1"] {
        if let Some(found) = find_file_recursive(dir, &|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
        }) {
            return Some(found);
        }
    }

    None
}

fn find_file_recursive(dir: &Path, predicate: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && predicate(&path) {
            return Some(path);
        } else if path.is_dir() {
            subdirs.push(path);
        }
    }
    for sub in subdirs {
        if let Some(found) = find_file_recursive(&sub, predicate) {
            return Some(found);
        }
    }
    None
}

/// Instala ou atualiza um programa do catálogo para `install_root/<app_id>`.
pub fn install_or_update_app(
    app: &ResolvedApp,
    install_root: &Path,
    on_progress: &dyn Fn(u64, Option<u64>),
) -> Result<InstalledApp, String> {
    let url = app
        .download_url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| format!("'{}' não possui URL de download configurada.", app.raw.name))?;

    let safe_id: String = app
        .raw
        .id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();

    let final_dir = install_root.join(&safe_id);
    let staging_dir = install_root.join(format!(".staging_{safe_id}"));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("Erro ao criar pasta temporária: {e}"))?;

    let default_name = app
        .asset_name
        .clone()
        .unwrap_or_else(|| format!("{safe_id}.bin"));
    let downloaded_name = filename_from_url(url, &default_name);
    let downloaded_path = staging_dir.join(&downloaded_name);

    if let Err(e) = download_to_file(url, &downloaded_path, on_progress) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(e);
    }

    let is_zip = downloaded_name.to_lowercase().ends_with(".zip")
        || app
            .asset_name
            .as_deref()
            .map(|n| n.to_lowercase().ends_with(".zip"))
            .unwrap_or(false);
    if is_zip {
        let extract_dir = staging_dir.join("extracted");
        fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("Erro ao criar pasta de extração: {e}"))?;
        if let Err(e) = extract_zip_safe(&downloaded_path, &extract_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(e);
        }
        let _ = fs::remove_file(&downloaded_path);

        // Troca atômica simples: remove instalação anterior só após extrair tudo com sucesso.
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir).map_err(|e| {
                format!(
                    "Feche o programa '{}' antes de atualizar (erro ao remover pasta antiga: {e})",
                    app.raw.name
                )
            })?;
        }
        fs::create_dir_all(install_root)
            .map_err(|e| format!("Erro ao criar pasta raiz de apps: {e}"))?;
        fs::rename(&extract_dir, &final_dir)
            .map_err(|e| format!("Erro ao mover arquivos para {}: {e}", final_dir.display()))?;
        let _ = fs::remove_dir_all(&staging_dir);
    } else {
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir).map_err(|e| {
                format!(
                    "Feche o programa '{}' antes de atualizar (erro ao substituir arquivo antigo: {e})",
                    app.raw.name
                )
            })?;
        }
        fs::create_dir_all(&final_dir)
            .map_err(|e| format!("Erro ao criar pasta do app: {e}"))?;
        let target_file = final_dir.join(&downloaded_name);
        fs::rename(&downloaded_path, &target_file)
            .map_err(|e| format!("Erro ao mover executável para {}: {e}", target_file.display()))?;
        let _ = fs::remove_dir_all(&staging_dir);
    }

    let executable_path = find_executable_in_dir(&final_dir, app.raw.executable.as_deref())
        .ok_or_else(|| {
            format!(
                "Instalado em {}, mas nenhum executável (.exe/.bat/.py/.ps1) foi encontrado. Defina 'executable' no catalog.json.",
                final_dir.display()
            )
        })?;

    let version = app
        .latest_version
        .clone()
        .unwrap_or_else(|| "1.0.0".to_string());

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    Ok(InstalledApp {
        id: app.raw.id.clone(),
        version,
        install_dir: final_dir,
        executable_path,
        installed_at_unix: now,
    })
}

pub fn launch_app(installed: &InstalledApp) -> Result<(), String> {
    if !installed.executable_path.exists() {
        return Err(format!(
            "Executável não encontrado: {}",
            installed.executable_path.display()
        ));
    }

    let work_dir = installed
        .executable_path
        .parent()
        .unwrap_or(&installed.install_dir);

    let ext = installed
        .executable_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    let spawn_result = match ext.as_str() {
        "py" => {
            let mut c = Command::new("python");
            c.arg(&installed.executable_path);
            c.current_dir(work_dir).spawn()
        }
        "ps1" => {
            let mut c = Command::new("powershell");
            c.args(["-ExecutionPolicy", "Bypass", "-File"])
                .arg(&installed.executable_path);
            c.current_dir(work_dir).spawn()
        }
        "bat" | "cmd" => {
            let mut c = Command::new("cmd");
            c.args(["/C"]).arg(&installed.executable_path);
            c.current_dir(work_dir).spawn()
        }
        _ => Command::new(&installed.executable_path)
            .current_dir(work_dir)
            .spawn(),
    };

    match spawn_result {
        Ok(_) => Ok(()),
        // ERROR_ELEVATION_REQUIRED (740): executáveis com requireAdministrator no manifest (ex: GProxy)
        Err(e) if e.raw_os_error() == Some(740) => {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;
                Command::new("cmd")
                    .args(["/C", "start", ""])
                    .arg(&installed.executable_path)
                    .current_dir(work_dir)
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .map_err(|err| {
                        format!(
                            "Erro ao solicitar elevação para {}: {err}",
                            installed.executable_path.display()
                        )
                    })?;
                Ok(())
            }
            #[cfg(not(windows))]
            {
                Err(format!(
                    "Erro ao abrir {}: {e}",
                    installed.executable_path.display()
                ))
            }
        }
        Err(e) => Err(format!(
            "Erro ao abrir {}: {e}",
            installed.executable_path.display()
        )),
    }
}

pub fn uninstall_app(installed: &InstalledApp) -> Result<(), String> {
    if installed.install_dir.exists() {
        fs::remove_dir_all(&installed.install_dir).map_err(|e| {
            format!(
                "Não foi possível remover {} (verifique se o programa está fechado): {e}",
                installed.install_dir.display()
            )
        })?;
    }
    Ok(())
}

pub fn open_folder(path: &Path) -> Result<(), String> {
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map_err(|e| format!("Erro ao abrir pasta no Explorer: {e}"))?;
    Ok(())
}

pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("URL inválida para abrir no navegador.".to_string());
    }
    Command::new("cmd")
        .args(["/C", "start", "", trimmed])
        .spawn()
        .map_err(|e| format!("Erro ao abrir navegador: {e}"))?;
    Ok(())
}

/// Remove sobras de versões antigas (`*.old.exe`) após uma auto-atualização do Hub.
pub fn cleanup_old_exe() {
    if let Ok(current) = std::env::current_exe() {
        let old = current.with_extension("old.exe");
        if old.exists() {
            let _ = fs::remove_file(old);
        }
    }
}

/// Atualiza o próprio executável do Hub no Windows:
/// baixa o novo `.exe` (ou extrai de `.zip`), renomeia o atual para `.old.exe`,
/// move o novo para o caminho atual, inicia o novo e encerra o processo atual.
pub fn perform_hub_self_update(
    download_url: &str,
    asset_name: Option<&str>,
    on_progress: &dyn Fn(u64, Option<u64>),
) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Não foi possível localizar o executável atual: {e}"))?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Diretório do executável inválido.".to_string())?;

    let url_is_zip = download_url
        .split(['?', '#'])
        .next()
        .unwrap_or(download_url)
        .to_lowercase()
        .ends_with(".zip");
    let asset_is_zip = asset_name
        .map(|n| n.to_lowercase().ends_with(".zip"))
        .unwrap_or(false);
    let is_zip = url_is_zip || asset_is_zip;

    let new_exe_path = current_exe.with_extension("new.exe");
    let old_exe_path = current_exe.with_extension("old.exe");
    let _ = fs::remove_file(&new_exe_path);
    let _ = fs::remove_file(&old_exe_path);

    if is_zip {
        let tmp_zip = exe_dir.join(".hub_update.zip");
        let tmp_extract = exe_dir.join(".hub_update_extract");
        let _ = fs::remove_file(&tmp_zip);
        let _ = fs::remove_dir_all(&tmp_extract);

        download_to_file(download_url, &tmp_zip, on_progress)?;
        fs::create_dir_all(&tmp_extract)
            .map_err(|e| format!("Erro ao criar pasta temporária de atualização: {e}"))?;
        extract_zip_safe(&tmp_zip, &tmp_extract)?;
        let _ = fs::remove_file(&tmp_zip);

        let extracted_exe = find_executable_in_dir(&tmp_extract, Some("kammal-entertainment.exe"))
            .ok_or_else(|| "Nenhum .exe encontrado dentro do .zip de atualização do Hub.".to_string())?;
        fs::rename(&extracted_exe, &new_exe_path)
            .map_err(|e| format!("Erro ao preparar novo executável: {e}"))?;
        let _ = fs::remove_dir_all(&tmp_extract);
    } else {
        download_to_file(download_url, &new_exe_path, on_progress)?;
    }

    // No Windows, um executável em execução pode ser renomeado (mas não sobrescrito diretamente).
    fs::rename(&current_exe, &old_exe_path).map_err(|e| {
        let _ = fs::remove_file(&new_exe_path);
        format!("Não foi possível substituir o Hub atual (permissão ou antivírus): {e}")
    })?;

    if let Err(e) = fs::rename(&new_exe_path, &current_exe) {
        // Reverte para não deixar o usuário sem executável.
        let _ = fs::rename(&old_exe_path, &current_exe);
        return Err(format!("Falha ao ativar novo executável do Hub: {e}"));
    }

    Command::new(&current_exe)
        .spawn()
        .map_err(|e| format!("Atualizado, mas falhou ao reiniciar automaticamente: {e}"))?;

    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CatalogApp;

    #[test]
    fn installs_and_uninstalls_from_local_zip() {
        let base = std::env::temp_dir().join(format!(
            "carinhato_hub_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let zip_path = base.join("demo_app.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("DemoFolder/run.bat", opts).unwrap();
            zw.write_all(b"@echo off\necho ok\n").unwrap();
            zw.finish().unwrap();
        }

        let app = ResolvedApp {
            raw: CatalogApp {
                id: "demo-app".to_string(),
                name: "Demo App".to_string(),
                author: "Teste".to_string(),
                category: "Utilitários".to_string(),
                description: "App de teste".to_string(),
                version: Some("1.2.0".to_string()),
                download_url: Some(zip_path.to_string_lossy().to_string()),
                github_repo: None,
                asset_match: None,
                executable: Some("run.bat".to_string()),
                repo_url: None,
                changelog: None,
                tags: vec![],
            },
            latest_version: Some("1.2.0".to_string()),
            download_url: Some(zip_path.to_string_lossy().to_string()),
            changelog: None,
            asset_name: Some("demo_app.zip".to_string()),
            resolve_error: None,
        };

        let install_root = base.join("apps");
        let installed = install_or_update_app(&app, &install_root, &|_, _| {}).unwrap();
        assert_eq!(installed.version, "1.2.0");
        assert!(installed.executable_path.exists());
        assert_eq!(
            installed.executable_path.file_name().unwrap().to_str().unwrap(),
            "run.bat"
        );

        uninstall_app(&installed).unwrap();
        assert!(!installed.install_dir.exists());
        let _ = fs::remove_dir_all(&base);
    }
}
