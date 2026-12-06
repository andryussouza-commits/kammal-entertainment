use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Formato do arquivo `catalog.json` hospedado no repositório Git.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Catalog {
    #[serde(default)]
    pub hub_name: Option<String>,
    #[serde(default)]
    pub hub_update: Option<HubUpdateInfo>,
    #[serde(default)]
    pub apps: Vec<CatalogApp>,
}

/// Metadados opcionais para auto-atualização do próprio Launcher.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HubUpdateInfo {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub github_repo: Option<String>,
    #[serde(default)]
    pub asset_match: Option<String>,
    #[serde(default)]
    pub changelog: Option<String>,
}

/// Entrada de um programa dentro do `catalog.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogApp {
    pub id: String,
    pub name: String,
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default)]
    pub description: String,
    /// Versão explícita (opcional se `github_repo` estiver definido).
    #[serde(default)]
    pub version: Option<String>,
    /// URL direta para `.exe`, `.zip` ou script (opcional se `github_repo` estiver definido).
    #[serde(default)]
    pub download_url: Option<String>,
    /// Repositório GitHub `"usuario/repo"` para buscar a última Release automaticamente.
    #[serde(default)]
    pub github_repo: Option<String>,
    /// Filtro de substring para escolher o arquivo certo nas Releases (ex: ".zip", "win64").
    #[serde(default)]
    pub asset_match: Option<String>,
    /// Nome/caminho relativo do executável dentro do `.zip` (ex: "MeuApp.exe" ou "bin/app.exe").
    #[serde(default)]
    pub executable: Option<String>,
    /// Link opcional para abrir o repositório no navegador.
    #[serde(default)]
    pub repo_url: Option<String>,
    #[serde(default)]
    pub changelog: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_author() -> String {
    "Equipe".to_string()
}

fn default_category() -> String {
    "Geral".to_string()
}

/// App do catálogo após resolver versão/link de download (incluindo GitHub Releases).
#[derive(Debug, Clone)]
pub struct ResolvedApp {
    pub raw: CatalogApp,
    pub latest_version: Option<String>,
    pub download_url: Option<String>,
    pub changelog: Option<String>,
    pub asset_name: Option<String>,
    pub resolve_error: Option<String>,
}

/// Informações resolvidas sobre atualização disponível para o próprio Hub.
#[derive(Debug, Clone)]
pub struct ResolvedHubUpdate {
    pub latest_version: String,
    pub download_url: String,
    pub changelog: Option<String>,
    pub asset_name: Option<String>,
}

/// Registro local de um programa instalado na máquina do usuário.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledApp {
    pub id: String,
    pub version: String,
    pub install_dir: PathBuf,
    pub executable_path: PathBuf,
    pub installed_at_unix: u64,
}

/// Configuração persistida ou distribuída junto com o `.exe` (`hub_config.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubConfig {
    /// URL raw do `catalog.json` no Git (GitHub/GitLab/Gitea) ou caminho local.
    #[serde(default)]
    pub catalog_url: String,
    /// Repositório GitHub `"usuario/repo"` para auto-update do Hub (opcional).
    #[serde(default)]
    pub hub_github_repo: String,
    /// Filtro opcional do asset do Hub nas Releases (ex: "kammal-entertainment" ou ".exe").
    #[serde(default)]
    pub hub_asset_match: String,
    /// Pasta raiz onde os programas serão instalados.
    pub install_root: PathBuf,
    /// Verificar atualizações automaticamente ao abrir o Hub.
    #[serde(default = "default_true")]
    pub auto_check_on_startup: bool,
}

fn default_true() -> bool {
    true
}

impl Default for HubConfig {
    fn default() -> Self {
        let default_install = directories::BaseDirs::new()
            .map(|b| b.data_local_dir().join("KammalEntertainment").join("apps"))
            .unwrap_or_else(|| PathBuf::from("KammalEntertainmentApps"));

        Self {
            catalog_url: "https://raw.githubusercontent.com/andryussouza-commits/kammal-entertainment/main/catalog.json".to_string(),
            hub_github_repo: "andryussouza-commits/kammal-entertainment".to_string(),
            hub_asset_match: "kammal-entertainment.exe".to_string(),
            install_root: default_install,
            auto_check_on_startup: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HubState {
    pub config: HubConfig,
    #[serde(default)]
    pub installed: HashMap<String, InstalledApp>,
    #[serde(default)]
    pub last_sync_label: Option<String>,
}
