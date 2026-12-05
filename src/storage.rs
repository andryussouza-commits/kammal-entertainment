use crate::models::{HubConfig, HubState};
use std::fs;
use std::path::{Path, PathBuf};

pub fn app_data_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|b| b.data_local_dir().join("KammalEntertainment"))
        .unwrap_or_else(|| PathBuf::from(".kammal_entertainment"))
}

pub fn state_file_path() -> PathBuf {
    app_data_dir().join("state.json")
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Carrega o estado salvo em `%LOCALAPPDATA%\KammalEntertainment\state.json`.
/// Se for a primeira execução, tenta importar `hub_config.json` ao lado do `.exe`
/// e detecta automaticamente um `catalog.json` local ao lado do `.exe` se nenhuma URL estiver configurada.
pub fn load_state() -> HubState {
    let state_path = state_file_path();
    if let Ok(content) = fs::read_to_string(&state_path) {
        if let Ok(mut state) = serde_json::from_str::<HubState>(&content) {
            if state.config.catalog_url.trim().is_empty() {
                if let Some(bundled) = find_bundled_config() {
                    if !bundled.catalog_url.trim().is_empty() {
                        state.config.catalog_url = bundled.catalog_url;
                    }
                    if state.config.hub_github_repo.trim().is_empty()
                        && !bundled.hub_github_repo.trim().is_empty()
                    {
                        state.config.hub_github_repo = bundled.hub_github_repo;
                    }
                }
            }
            return state;
        }
    }

    let mut config = find_bundled_config().unwrap_or_default();
    if config.catalog_url.trim().is_empty() {
        let local_catalog = exe_dir().join("catalog.json");
        if local_catalog.exists() {
            config.catalog_url = local_catalog.to_string_lossy().to_string();
        }
    }

    HubState {
        config,
        installed: Default::default(),
        last_sync_label: None,
    }
}

fn find_bundled_config() -> Option<HubConfig> {
    let candidate = exe_dir().join("hub_config.json");
    let raw = fs::read_to_string(candidate).ok()?;
    serde_json::from_str::<HubConfig>(&raw).ok()
}

pub fn save_state(state: &HubState) -> Result<(), String> {
    let path = state_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Falha ao criar pasta de dados ({}): {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(state)
        .map_err(|e| format!("Falha ao serializar estado: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Falha ao salvar state.json: {e}"))
}

pub fn write_sample_catalog(target_path: &Path) -> Result<(), String> {
    let sample = r#"{
  "hub_name": "Kammal Entertainment",
  "hub_update": {
    "github_repo": "SEU_USUARIO/kammal-entertainment",
    "asset_match": ".exe"
  },
  "apps": [
    {
      "id": "exemplo-ferramenta",
      "name": "Ferramenta da Equipe (Exemplo)",
      "author": "Kammal Entertainment",
      "category": "Utilitários",
      "description": "Edite este catalog.json e suba no seu repositório Git (GitHub/GitLab). Você pode apontar para GitHub Releases ou para um link direto .exe / .zip.",
      "version": "1.0.0",
      "download_url": "",
      "github_repo": "SEU_USUARIO/meu-programa",
      "asset_match": ".zip",
      "executable": "MeuPrograma.exe",
      "repo_url": "https://github.com/SEU_USUARIO/meu-programa",
      "changelog": "Versão inicial publicada no Git.",
      "tags": ["windows", "rust"]
    }
  ]
}
"#;
    fs::write(target_path, sample)
        .map_err(|e| format!("Erro ao gravar {}: {e}", target_path.display()))
}
