use semver::Version;

/// Normaliza uma string de versão removendo prefixo `v`/`V` e espaços.
pub fn normalize_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).to_string()
}

fn parse_flexible_semver(raw: &str) -> Option<Version> {
    let cleaned = normalize_version(raw);
    if let Ok(v) = Version::parse(&cleaned) {
        return Some(v);
    }

    // Aceita formatos curtos como "1.2" ou "1" convertendo para "1.2.0" / "1.0.0".
    let parts: Vec<&str> = cleaned.split('.').collect();
    if parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        return Version::parse(&format!("{}.{}.0", parts[0], parts[1])).ok();
    }
    if parts.len() == 1 && !parts[0].is_empty() && parts[0].chars().all(|c| c.is_ascii_digit()) {
        return Version::parse(&format!("{}.0.0", parts[0])).ok();
    }
    None
}

/// Retorna `true` se `remote` representa uma versão mais nova que `local`.
pub fn is_newer_version(remote: &str, local: &str) -> bool {
    let r_norm = normalize_version(remote);
    let l_norm = normalize_version(local);

    if r_norm.is_empty() || r_norm == l_norm {
        return false;
    }

    if let (Some(rv), Some(lv)) = (parse_flexible_semver(&r_norm), parse_flexible_semver(&l_norm)) {
        return rv > lv;
    }

    // Fallback numérico simples para versões com 4 partes (ex: 2026.12.5.1)
    let r_nums: Option<Vec<u64>> = r_norm.split('.').map(|s| s.parse::<u64>().ok()).collect();
    let l_nums: Option<Vec<u64>> = l_norm.split('.').map(|s| s.parse::<u64>().ok()).collect();
    if let (Some(mut rn), Some(mut ln)) = (r_nums, l_nums) {
        let max_len = rn.len().max(ln.len());
        rn.resize(max_len, 0);
        ln.resize(max_len, 0);
        return rn > ln;
    }

    // Para tags arbitrárias (ex: hash/data diferente), considera diferente como atualização.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_prefixes() {
        assert!(is_newer_version("v1.2.0", "1.1.9"));
        assert!(is_newer_version("1.10.0", "1.2.0"));
        assert!(is_newer_version("1.3", "1.2.5"));
        assert!(!is_newer_version("v1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.1.0"));
    }
}
