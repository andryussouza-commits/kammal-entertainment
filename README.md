# Kammal Entertainment Hub

Launcher desktop leve desenvolvido **100% em Rust** para centralizar, distribuir e atualizar automaticamente os programas e jogos criados pela equipe **Kammal Entertainment**.

> **Por que este projeto existe?**  
> Em vez de ficar enviando arquivos `.exe` manualmente pelo Discord/WhatsApp a cada nova versão, o Hub lê um catálogo hospedado no próprio Git (`catalog.json` + GitHub Releases), identifica atualizações assim que é aberto e permite baixar, instalar, executar e atualizar qualquer programa com um clique — incluindo o próprio launcher.

---

## Principais funcionalidades

- **Sincronização automática com o Git ao abrir:** busca o `catalog.json` em segundo plano sem travar a interface.
- **Integração nativa com GitHub Releases:** basta informar `"github_repo": "usuario/repo"` no catálogo que o Hub consulta a última release, exibe as notas da versão e seleciona o `.exe` ou `.zip` correto.
- **Auto-atualização do próprio Launcher (`.exe`):** quando há uma versão mais nova do Hub publicada, um aviso aparece no topo para baixar o novo executável, substituir o antigo e reiniciar automaticamente.
- **Instalação e extração portátil:** baixa com barra de progresso, descompacta arquivos `.zip` automaticamente, registra a versão instalada localmente e executa `.exe`, `.bat`, `.cmd`, `.py` ou `.ps1`.
- **Atualização em lote e filtros:** busca por nome/autor/tag, filtro por categoria/autor, abas (*Todos*, *Instalados*, *Atualizações*) e botão **Atualizar Tudo**.
- **Executável único e leve (~4,6 MB):** compilado sem janela de console e sem depender de runtimes externos (Node, Python ou WebView2).

---

## Arquitetura técnica (Rust)

| Módulo | Responsabilidade |
| :--- | :--- |
| [`src/main.rs`](src/main.rs) | Inicialização da janela nativa (`eframe`/`egui`) e limpeza de binários antigos pós-update |
| [`src/app.rs`](src/app.rs) | Interface gráfica escura, filtros, cartões de apps, barra de progresso e tela de configurações |
| [`src/git_sync.rs`](src/git_sync.rs) | Leitura do `catalog.json` (GitHub/GitLab/local) e consultas à API de Releases do GitHub via `ureq` |
| [`src/installer.rs`](src/installer.rs) | Download em streaming, extração segura de `.zip`, execução dos programas e auto-update no Windows |
| [`src/models.rs`](src/models.rs) | Estruturas de catálogo, estado instalado e configurações (`serde`/`serde_json`) |
| [`src/storage.rs`](src/storage.rs) | Persistência em `%LOCALAPPDATA%\KammalEntertainment\state.json` e suporte a `hub_config.json` |
| [`src/version.rs`](src/version.rs) | Comparação flexível de versões (`semver` + fallback numérico) |

---

## Como usar (para amigos / usuários)

1. Baixe o arquivo **`kammal-entertainment.exe`** na aba **[Releases](https://github.com/andryussouza-commits/kammal-entertainment/releases)** deste repositório.
2. Execute o `kammal-entertainment.exe` (não precisa instalar nada).
3. Ele já vem pré-configurado para ler o [`catalog.json`](https://raw.githubusercontent.com/andryussouza-commits/kammal-entertainment/main/catalog.json) deste repositório e verificar atualizações automaticamente ao abrir.
4. Clique em **⬇ Instalar** nos programas desejados e depois em **▶ Abrir**. Sempre que alguém lançar uma versão nova, o Hub avisa logo ao abrir!

---

## Como adicionar um novo `.exe` ao Hub

Edite o arquivo [`catalog.json`](catalog.json) neste repositório adicionando um novo item em `"apps"`:

```json
{
  "id": "meu-jogo",
  "name": "Meu Jogo",
  "author": "Seu Nome",
  "category": "Jogos",
  "description": "Descrição curta do programa.",
  "github_repo": "SEU_USUARIO/meu-jogo",
  "asset_match": ".exe",
  "executable": "MeuJogo.exe",
  "tags": ["jogo", "windows"]
}
```

> Também é possível usar `"version"` e `"download_url"` diretos caso o arquivo não esteja em GitHub Releases.

---

## Como compilar a partir do código-fonte

Requisitos: [Rust (`cargo`)](https://www.rust-lang.org/).

```powershell
cargo test
cargo build --release
```

O executável final será gerado em `target/release/kammal-entertainment.exe`.
