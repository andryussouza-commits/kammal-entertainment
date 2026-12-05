use crate::models::{
    Catalog, CatalogApp, HubConfig, HubUpdateInfo, ResolvedApp, ResolvedHubUpdate, APP_VERSION,
};
use crate::version::{is_newer_version, normalize_version};
use serde::Deserialize;
use std::fs;
use std::path::Path;
use std::time::Duration;

const USER_AGENT: &str = concat!("KammalEntertainment/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug)]
pub struct SyncOutput {
    pub hub_name: Option<String>,
    pub apps: Vec<ResolvedApp>,
    pub hub_update: Option<ResolvedHubUpdate>,
    pub warnings: Vec<String>,
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(25))
        .user_agent(USER_AGENT)
        .build()
}

/// Converte links normais de arquivo no GitHub/GitLab para URL raw quando possível.
pub fn normalize_git_raw_url(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Ex: https://github.com/user/repo/blob/main/catalog.json
    //  -> https://raw.githubusercontent.com/user/repo/main/catalog.json
    if let Some(rest) = trimmed.strip_prefix("https://github.com/") {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() >= 5 && parts[2] == "blob" {
            let owner = parts[0];
            let repo = parts[1];
            let branch_and_path = parts[3..].join("/");
            return format!("https://raw.githubusercontent.com/{owner}/{repo}/{branch_and_path}");
        }
    }

    // Ex: https://gitlab.com/user/repo/-/blob/main/catalog.json
    //  -> https://gitlab.com/user/repo/-/raw/main/catalog.json
    if trimmed.contains("gitlab.com/") && trimmed.contains("/-/blob/") {
        return trimmed.replace("/-/blob/", "/-/raw/");
    }

    trimmed.to_string()
}

fn normalize_github_repo(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    let cleaned = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .unwrap_or(s)
        .trim_end_matches(".git");

    let parts: Vec<&str> = cleaned.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 2 {
        Some(format!("{}/{}", parts[0], parts[1]))
    } else {
        None
    }
}

fn load_catalog_json(source: &str) -> Result<Catalog, String> {
    let normalized = normalize_git_raw_url(source);
    if normalized.is_empty() {
        return Err("Nenhuma URL do Git ou arquivo catalog.json foi configurada.".to_string());
    }

    let raw_text = if normalized.starts_with("http://") || normalized.starts_with("https://") {
        let agent = http_agent();
        let resp = agent
            .get(&normalized)
            .set("Cache-Control", "no-cache")
            .call()
            .map_err(|e| format!("Erro ao baixar catálogo do Git ({normalized}): {e}"))?;
        resp.into_string()
            .map_err(|e| format!("Erro ao ler resposta do catálogo: {e}"))?
    } else {
        let path_str = normalized.strip_prefix("file:///").unwrap_or(&normalized);
        let path = Path::new(path_str);
        fs::read_to_string(path)
            .map_err(|e| format!("Erro ao abrir arquivo local ({}): {e}", path.display()))?
    };

    serde_json::from_str::<Catalog>(&raw_text)
        .map_err(|e| format!("JSON do catalog.json inválido: {e}"))
}

fn fetch_latest_github_release(repo: &str) -> Result<GithubRelease, String> {
    let agent = http_agent();
    let latest_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    match agent
        .get(&latest_url)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(resp) => resp
            .into_json::<GithubRelease>()
            .map_err(|e| format!("Erro ao ler release de {repo}: {e}")),
        Err(ureq::Error::Status(404, _)) => {
            // Se não houver release marcada como "latest" (ex: só pre-release), pega a primeira da lista.
            let list_url = format!("https://api.github.com/repos/{repo}/releases?per_page=1");
            let resp = agent
                .get(&list_url)
                .set("Accept", "application/vnd.github+json")
                .call()
                .map_err(|e| format!("Erro ao listar releases de {repo}: {e}"))?;
            let list = resp
                .into_json::<Vec<GithubRelease>>()
                .map_err(|e| format!("Erro ao ler lista de releases de {repo}: {e}"))?;
            list.into_iter()
                .next()
                .ok_or_else(|| format!("Repositório {repo} ainda não possui releases publicadas."))
        }
        Err(e) => Err(format!("Falha ao consultar GitHub Releases de {repo}: {e}")),
    }
}

fn pick_best_asset<'a>(
    assets: &'a [GithubAsset],
    pattern: Option<&str>,
) -> Option<&'a GithubAsset> {
    if assets.is_empty() {
        return None;
    }

    if let Some(pat) = pattern.map(str::trim).filter(|p| !p.is_empty()) {
        let pat_lower = pat.to_lowercase();
        if let Some(found) = assets
            .iter()
            .find(|a| a.name.to_lowercase().contains(&pat_lower))
        {
            return Some(found);
        }
    }

    // Prioriza arquivos executáveis / compactados comuns no Windows.
    for ext in [".exe", ".zip", ".bat", ".py", ".ps1"] {
        if let Some(found) = assets
            .iter()
            .find(|a| a.name.to_lowercase().ends_with(ext))
        {
            return Some(found);
        }
    }

    assets.first()
}

fn resolve_app(app: CatalogApp) -> ResolvedApp {
    let mut latest_version = app.version.clone().map(|v| normalize_version(&v));
    let mut download_url = app
        .download_url
        .clone()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    let mut changelog = app.changelog.clone();
    let mut asset_name = None;
    let mut resolve_error = None;

    if let Some(repo_raw) = app.github_repo.as_deref() {
        if let Some(repo) = normalize_github_repo(repo_raw) {
            // Não consulta API se for o placeholder de exemplo.
            if !repo.starts_with("SEU_USUARIO/") {
                match fetch_latest_github_release(&repo) {
                    Ok(rel) => {
                        latest_version = Some(normalize_version(&rel.tag_name));
                        if changelog.as_deref().unwrap_or("").trim().is_empty() {
                            changelog = rel.body.filter(|b| !b.trim().is_empty());
                        }
                        if let Some(asset) = pick_best_asset(&rel.assets, app.asset_match.as_deref())
                        {
                            download_url = Some(asset.browser_download_url.clone());
                            asset_name = Some(asset.name.clone());
                        } else if download_url.is_none() {
                            resolve_error = Some(format!(
                                "Release {} em {repo} sem arquivo anexado.",
                                rel.tag_name
                            ));
                        }
                    }
                    Err(err) => {
                        if download_url.is_none() {
                            resolve_error = Some(err);
                        }
                    }
                }
            }
        }
    }

    ResolvedApp {
        raw: app,
        latest_version,
        download_url,
        changelog,
        asset_name,
        resolve_error,
    }
}

fn resolve_hub_update(
    info: Option<HubUpdateInfo>,
    fallback_repo: &str,
    fallback_asset_match: &str,
) -> Result<Option<ResolvedHubUpdate>, String> {
    let mut version = info
        .as_ref()
        .and_then(|i| i.version.as_deref())
        .map(normalize_version)
        .filter(|v| !v.is_empty());
    let mut download_url = info
        .as_ref()
        .and_then(|i| i.download_url.as_deref())
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    let mut changelog = info.as_ref().and_then(|i| i.changelog.clone());
    let mut asset_name = None;

    let has_explicit_direct_update = version.is_some() && download_url.is_some();
    let repo_candidate = info
        .as_ref()
        .and_then(|i| i.github_repo.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if has_explicit_direct_update { "" } else { fallback_repo });

    let asset_match = info
        .as_ref()
        .and_then(|i| i.asset_match.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_asset_match);

    if let Some(repo) = normalize_github_repo(repo_candidate) {
        if !repo.starts_with("SEU_USUARIO/") {
            let rel = fetch_latest_github_release(&repo)?;
            version = Some(normalize_version(&rel.tag_name));
            if changelog.as_deref().unwrap_or("").trim().is_empty() {
                changelog = rel.body.filter(|b| !b.trim().is_empty());
            }
            if let Some(asset) = pick_best_asset(&rel.assets, Some(asset_match)) {
                download_url = Some(asset.browser_download_url.clone());
                asset_name = Some(asset.name.clone());
            }
        }
    }

    if let (Some(ver), Some(url)) = (version, download_url) {
        if is_newer_version(&ver, APP_VERSION) {
            return Ok(Some(ResolvedHubUpdate {
                latest_version: ver,
                download_url: url,
                changelog,
                asset_name,
            }));
        }
    }

    Ok(None)
}

/// Sincroniza o catálogo do Git e resolve releases dos programas + atualização do Hub.
pub fn sync_from_git(config: &HubConfig) -> Result<SyncOutput, String> {
    let catalog = load_catalog_json(&config.catalog_url)?;
    let mut warnings = Vec::new();

    let resolved_apps: Vec<ResolvedApp> = catalog
        .apps
        .into_iter()
        .map(|app| {
            let r = resolve_app(app);
            if let Some(err) = &r.resolve_error {
                warnings.push(format!("{}: {}", r.raw.name, err));
            }
            r
        })
        .collect();

    let hub_update = match resolve_hub_update(
        catalog.hub_update,
        &config.hub_github_repo,
        &config.hub_asset_match,
    ) {
        Ok(up) => up,
        Err(err) => {
            warnings.push(format!("Auto-update do Hub: {err}"));
            None
        }
    };

    Ok(SyncOutput {
        hub_name: catalog.hub_name,
        apps: resolved_apps,
        hub_update,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_github_and_gitlab_blob_urls() {
        assert_eq!(
            normalize_git_raw_url("https://github.com/user/repo/blob/main/catalog.json"),
            "https://raw.githubusercontent.com/user/repo/main/catalog.json"
        );
        assert_eq!(
            normalize_git_raw_url("https://gitlab.com/user/repo/-/blob/main/catalog.json"),
            "https://gitlab.com/user/repo/-/raw/main/catalog.json"
        );
    }

    #[test]
    fn syncs_local_catalog_and_detects_hub_update() {
        let base = std::env::temp_dir().join(format!(
            "carinhato_sync_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let catalog_path = base.join("catalog.json");
        fs::write(
            &catalog_path,
            r#"{
              "hub_name": "Meu Hub",
              "hub_update": {
                "version": "9.9.9",
                "download_url": "https://example.com/hub.exe"
              },
              "apps": [
                {
                  "id": "app1",
                  "name": "App 1",
                  "author": "Amigo",
                  "version": "1.0.0",
                  "download_url": "https://example.com/app1.zip"
                }
              ]
            }"#,
        )
        .unwrap();

        let mut cfg = HubConfig::default();
        cfg.catalog_url = catalog_path.to_string_lossy().to_string();
        cfg.hub_github_repo.clear();
        let out = sync_from_git(&cfg).unwrap();

        assert_eq!(out.hub_name.as_deref(), Some("Meu Hub"));
        assert_eq!(out.apps.len(), 1);
        assert_eq!(out.apps[0].latest_version.as_deref(), Some("1.0.0"));
        assert_eq!(
            out.hub_update.as_ref().map(|u| u.latest_version.as_str()),
            Some("9.9.9")
        );

        let _ = fs::remove_dir_all(&base);
    }
}
