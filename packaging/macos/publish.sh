#!/bin/bash
# Puts dist/Blocks-macOS.pkg under the release `v<version>`; needs GH_TOKEN and the GITHUB_* variables of a workflow.
set -euo pipefail
cd "$(dirname "$0")/../.."

pkg=dist/Blocks-macOS.pkg
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag=v$version
url=https://github.com/$GITHUB_REPOSITORY/releases/latest/download/Blocks-macOS.pkg
notes=$(mktemp)
cat > "$notes" <<N
## Mac'e kurulum

**Terminal ile (önerilen):** Şu satırı Terminal'e yapıştır; Mac parolanı sorar.

\`\`\`bash
curl -fL -o /tmp/Blocks.pkg $url && sudo installer -pkg /tmp/Blocks.pkg -target /
\`\`\`

**İndirerek:** Aşağıdaki \`Blocks-macOS.pkg\` dosyasını indirip aç. Paket Apple'a kayıtlı bir geliştirici kimliğiyle imzalı olmadığı için macOS ilk açılışta engeller: uyarıyı kapat, **Sistem Ayarları → Gizlilik ve Güvenlik** sayfasının altındaki **Yine de Aç** düğmesine bas.

Kurulum \`blocks\` komutunu, yüklü değilse Rust'ı ve Apple komut satırı araçlarını kurar. Apple silicon ve Intel işlemcilerde, macOS 11 ve sonrasında çalışır. Güncellemek için aynı adımları tekrarla. Blocks'u daha önce \`cargo install\` ile kurduysan eski komut öne geçebilir; onu \`cargo uninstall blocks-lang\` ile kaldır.

---
\`main\` dalındaki her değişiklikte yeniden oluşturulur. Bu paket: \`${GITHUB_SHA:0:7}\`, $(date -u +"%Y-%m-%d %H:%M") UTC
SHA-256: \`$(shasum -a 256 "$pkg" | cut -d' ' -f1)\`
N

if gh release view "$tag" >/dev/null 2>&1; then
    gh api -X PATCH "repos/$GITHUB_REPOSITORY/git/refs/tags/$tag" -f sha="$GITHUB_SHA" -F force=true >/dev/null
    gh release upload "$tag" "$pkg" --clobber
    gh release edit "$tag" --title "Blocks $version" --notes-file "$notes" --latest
else
    gh release create "$tag" "$pkg" --target "$GITHUB_SHA" --title "Blocks $version" --notes-file "$notes" --latest
fi
