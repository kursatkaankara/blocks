#!/bin/bash
# Puts both installers under the release `v<version>`; needs GH_TOKEN and the GITHUB_* variables of a workflow.
set -euo pipefail
cd "$(dirname "$0")/../.."

pkgs=(dist/Blocks-Editor-macOS.pkg dist/Blocks-macOS.pkg)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag=v$version
url=https://github.com/$GITHUB_REPOSITORY/releases/latest/download
notes=$(mktemp)
cat > "$notes" <<N
| Paket | İçindekiler |
| :--- | :--- |
| **Blocks-Editor-macOS.pkg** | Blocks Editor: program yazmak, çalıştırmak ve doğrulamak için Mac uygulaması. Derleyici içindedir, başka bir şey gerekmez. İstersen Ayarlar'dan Ajan düğmesini açıp kodu, kurulu olan Claude Code'a yazdırabilirsin. |
| **Blocks-macOS.pkg** | Terminal ve yapay zekâ ajanları için \`blocks\` komutu. Yerel derleme için Rust'ı ve Apple komut satırı araçlarını da kurar. |

Apple silicon ve Intel işlemcilerde, macOS 11 ve sonrasında çalışırlar. İkisini birlikte de kurabilirsin.

## Kurulum

**Terminal ile (önerilen):** İstediğinin satırını Terminal'e yapıştır; Mac parolanı sorar.

Editör:
\`\`\`bash
curl -fL -o /tmp/Blocks-Editor.pkg $url/Blocks-Editor-macOS.pkg && sudo installer -pkg /tmp/Blocks-Editor.pkg -target /
\`\`\`

Komut:
\`\`\`bash
curl -fL -o /tmp/Blocks.pkg $url/Blocks-macOS.pkg && sudo installer -pkg /tmp/Blocks.pkg -target /
\`\`\`

**İndirerek:** Aşağıdaki paketi indirip aç. Paketler Apple'a kayıtlı bir geliştirici kimliğiyle imzalı olmadığı için macOS ilk açılışta engeller: uyarıyı kapat, **Sistem Ayarları → Gizlilik ve Güvenlik** sayfasının altındaki **Yine de Aç** düğmesine bas.

Güncellemek için aynı adımları tekrarla. Blocks'u daha önce \`cargo install\` ile kurduysan eski komut öne geçebilir; onu \`cargo uninstall blocks-lang\` ile kaldır.

---
\`main\` dalındaki her değişiklikte yeniden oluşturulur. Bu paketler: \`${GITHUB_SHA:0:7}\`, $(date -u +"%Y-%m-%d %H:%M") UTC

\`\`\`
$(cd dist && shasum -a 256 "${pkgs[@]#dist/}")
\`\`\`
N

if gh release view "$tag" >/dev/null 2>&1; then
    gh api -X PATCH "repos/$GITHUB_REPOSITORY/git/refs/tags/$tag" -f sha="$GITHUB_SHA" -F force=true >/dev/null
    gh release upload "$tag" "${pkgs[@]}" --clobber
    gh release edit "$tag" --title "Blocks $version" --notes-file "$notes" --latest
else
    gh release create "$tag" "${pkgs[@]}" --target "$GITHUB_SHA" --title "Blocks $version" --notes-file "$notes" --latest
fi
