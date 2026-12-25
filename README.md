# Blocks (`.blk`)

**Yapay zekâ ajanlarının hatayı kendi kendine bulup düzeltebilmesi için tasarlanmış, insanların rahatça okuyabildiği, yerel makine koduna derlenen bir programlama dili.**

Blocks'un temel kuralı şudur: **hiçbir hata sessizce geçmez.** Bir yanlış ya derleme anında düzeltme önerisiyle reddedilir ya da çalışırken tam yeri ve girdileriyle birlikte yakalanır. Bir yapay zekânın hatasız koda ulaşması ilk seferde kusursuz yazmasına değil, her turda ne yapacağını kesin olarak bilmesine bağlıdır.

```blocks
module finance.ledger

type Summary
    intent "Pozitif işlemlerin özeti"
    count: Int
    total: Int
    mean: Float
end

fn summarize(raw: List[Int]) -> Summary ! Str
    intent "Pozitif değerleri süzer; adet, toplam ve ortalamayı hesaplar"
    require len(raw) > 0 else "girdi listesi boş olamaz"
    ensure result.count > 0
    ensure result.total >= result.count

    let positives = raw |> filter(|x| x > 0)
    if is_empty(positives)
        return err "pozitif değer bulunamadı"
    end

    let total = sum(positives)
    let count = len(positives)
    return ok Summary(count: count, total: total, mean: to_float(total) / to_float(count))
end

fn main() uses io
    match summarize([12, -4, 25, 0, 38, 45])
        case ok(s) => println("Adet=${s.count}, Toplam=${s.total}, Ortalama=${s.mean}")
        case err(e) => println("Hata: ${e}")
    end
end

test "özet doğru hesaplanır"
    assert_eq(summarize([10, -1, 20]), ok Summary(count: 2, total: 30, mean: 15.0))
    assert_eq(summarize([]), err "girdi listesi boş olamaz")
    assert_eq(summarize([-3]), err "pozitif değer bulunamadı")
end

test "sıfır pozitif sayılmaz"
    assert_eq(summarize([0, 1]), ok Summary(count: 1, total: 1, mean: 1.0))
end
```

---

## Yapay Zekâ Döngüsü

```
blocks guide                  dili ve bütün hazır fonksiyonları tek sayfada öğren
blocks map / inspect          değişecek bloğu ve ihtiyaç duyduğu bağlamı al
blocks patch --from - --json  bloğu ve testlerini birlikte gönder
      │
      ├─ ok: true   → dosya güncellendi, bitti
      └─ ok: false  → dosyaya dokunulmadı; `next_action` ve `fix_hint` ne yapılacağını söyler, tekrar dene
```

Her `patch` ve `verify` aynı adımlardan geçer:

1. **Onarım (yalnızca `patch`):** Tek bir doğru karşılığı olan yazım hataları kendiliğinden düzeltilir: `&&`, `xs.len()`, `None`, `String`, unutulmuş `inout`, `let` ile tanımlanıp değiştirilen değişken. Yapılanlar `applied_fixes` altında listelenir. Karar gerektiren hiçbir şeye dokunulmaz; Blocks'ta olmayan yapılar (demet, istisna, liste üreteci) yerine ne yazılacağı söylenir. Aynı işi dosyalar için `blocks fix` yapar.
2. **Denetim:** Tipler, `inout` ayrıklığı, yetkiler, eksiksiz `match`, kullanılmayan sonuçlar, yer değiştirmiş argümanlar. Bütün blokların hataları tek seferde raporlanır.
3. **Testler:** Bütün `test` blokları simüle edilmiş bir dünyada çalışır; gerçek dosyalara, saate veya ortama dokunmaz. Sonsuz döngü ve sonsuz özyineleme durdurulup raporlanır.
4. **Üretilmiş girdiler:** Her fonksiyon, `require` ve `invariant` koşullarını sağlayan 200 girdiyle denenir. Dosya okuyan fonksiyonlara dosyalar da üretilir. Bir çökme veya bozulan sözleşme bulunursa girdi en küçük hâline indirgenir ve hazır bir `test` bloğu olarak geri verilir.
5. **Kapsam:** Hiçbir testin çalıştırmadığı satırlar listelenir.
6. **Sabitleme:** Kodda küçük değişiklikler denenir (`>=` yerine `>`, `+` yerine `-`, `5` yerine `6`). Sonucu değiştiren ama hiçbir testin fark etmediği bir değişiklik varsa `W_UNPINNED` bunu girdisi ve iki sonucuyla birlikte gösterir. Böylece testlerin kendisi de sınanmış olur.

`--strict` ile 5. ve 6. adımların uyarıları da hatadır.

Örnek: Aşağıdaki fonksiyonun hiç testi yok, ama `verify` boş listeyi kendisi bulur.

```
fn average(xs: List[Int]) -> Int
    return sum(xs) / len(xs)
end
```
```
error[T_DIV_ZERO] [in fn:average]: generated input breaks `fn:average`: `average([])` -> division by zero
```

Test yazılmış ama sınır değeri unutulmuşsa:

```
warning[W_UNPINNED] [in fn:grade]: no test or contract would notice these changes to `fn:grade`:
  line 2, `>=` to `>`: `grade(50)` then returns "fail" instead of "pass"
```

**Neyi garanti etmez:** `ok: true`, hiçbir aşamanın hata bulamadığı anlamına gelir; matematiksel bir ispat değildir. Hangi sonucun doğru olduğunu yalnızca görevin kendisi söyleyebilir: kodun yaptığını tekrar eden bir test, yanlışı da sabitler. Üretilen sayılar küçüktür; 64 bit sınırındaki taşmalar ancak çalışırken yakalanır. Bu yüzden `patch`, silinen ya da zayıflatılan test ve sözleşmeleri ayrıca bildirir.

---

## Dilin Temel Kararları

- **Bloklar `end` ile kapanır.** Girintinin anlamı yoktur; `blocks fmt` tek bir kanonik biçim üretir ve yorumları korur.
- **Değer anlamı.** Bir listeyi başka bir değişkene atamak veya fonksiyona vermek, sonradan yapılan değişikliğin öbür tarafta görünmesine yol açmaz.
- **`inout` iki uçta da yazılır:** `push(inout items, 3)`. Aynı değişken o ifadede başka yerde kullanılamaz (`E_ALIAS_INOUT`).
- **Gölgeleme yoktur.** Döngü içinde `let t = t + x` yazıp güncellemeyi kaybetmek derleme hatasıdır.
- **Gizli yan etki yoktur.** Konsol, dosya, ortam, saat ve rastgelelik `uses io`, `uses fs.read` gibi bildirimler ister. `blocks audit` kimin neye eriştiğini gösterir.
- **`null` ve istisna yoktur.** `T?` ve `T ! E` kullanılır; dönen bir hatayı görmezden gelmek derleme hatasıdır.
- **Tam sayı taşması, sıfıra bölme ve geçersiz indis** her iki arka uçta da aynı kod ve konumla durdurulur.
- **Sözleşmeler çalışır.** `require` çağıranın, `ensure` fonksiyonun sorumluluğudur; `old(x)` girişteki değeri verir. Bir `type` içindeki `invariant` o tipin her değeri için, her değişiklikten sonra geçerlidir.
- **Testler kural da anlatabilir.** `test "..." for xs: List[Int]` 200 üretilmiş girdiyle çalışır; kaydet ve geri yükle gibi kurallar için uygundur.
- **Kalıplar iç içe yazılabilir:** `case some(Token.Num(n)) if n > 0 => n`. Unutulan durum örneğiyle birlikte bildirilir.
- **Genel fonksiyonlar vardır:** `fn first[T](xs: List[T]) -> T?`.
- **Yer değiştirmiş argümanlar yakalanır.** `fn move(from, to)` için `move(to, from)` derlenmez; gerçekten isteniyorsa `move(from: to, to: from)` yazılır.

Ayrıntılar: [docs/SPEC.md](docs/SPEC.md). Ajan talimatları: [AGENTS.md](AGENTS.md).

---

## Kurulum ve Kullanım

### Blocks Editor (Mac)

Program yazmak, çalıştırmak ve doğrulamak için küçük bir Mac uygulaması. Derleyici içindedir; Terminal'e de başka bir kuruluma da gerek yoktur. Terminal'e yapıştır, Mac parolanı sorar:

```bash
curl -fL -o /tmp/Blocks-Editor.pkg https://github.com/kursatkaankara/blocks/releases/latest/download/Blocks-Editor-macOS.pkg && sudo installer -pkg /tmp/Blocks-Editor.pkg -target /
```

Uygulamalar klasöründe **Blocks Editor** olarak durur, `.blk` dosyaları çift tıklayınca onda açılır.

| Düğme | Kısayol | İşi |
| :--- | :--- | :--- |
| Çalıştır | ⌘R | Kaydeder ve çalıştırır. Program girdi beklerse alttaki satırdan yazılır; `args()` değerleri **Argümanlar** alanından gelir. |
| Durdur | ⌘. | Çalışan programı durdurur. |
| Doğrula | ⌘U | `blocks verify`: testler, üretilmiş girdiler, test edilmemiş yerler. Önerilen test tek tıklamayla eklenir. |
| Onar | ⇧⌘E | Tek bir doğru karşılığı olan hataları düzeltir. |
| Biçimlendir | ⇧⌘F | Kodu standart biçime getirir. |
| Derle | ⌘B | Tek başına çalışan bir program oluşturur; bunun için Rust gerekir (aşağıdaki paket kurar). |
| Ajan | ⌘J | Yapay zekâ ajanını açar. **Ayarlar**'dan (⌘,) açılıp kapatılır, başlangıçta kapalıdır. |

**Yapay zekâ ile kodlama:** Ajan düğmesi, Mac'inde kurulu olan [Claude Code](https://code.claude.com/docs/en/setup)'u editörün yanındaki bir Terminal penceresinde, dosyanın klasöründe başlatır. Ne istediğini oraya yazarsın; değişiklikler editörde hemen görünür. Ajan, dili ve editörün içindeki derleyiciyi hazır bilir: kılavuzu okur, kodu testleriyle yazar ve doğrular. Girişi Claude Code kendisi, kendi hesabınla yapar; editör hesap bilgilerini görmez. Klasöre güvenip güvenmediğini ve hangi değişikliklere izin verdiğini de o sorar.

Kod yazarken hatalar hemen işaretlenir, bloklar girintisi ve `end` satırıyla birlikte açılır. Bir yapay zekâ ajanı aynı dosyayı değiştirirse, sende kaydedilmemiş değişiklik yoksa pencere yeni hâlini gösterir. Kaldırmak için uygulamayı Çöp Sepeti'ne taşı.

### `blocks` komutu (Mac)

Terminal'de çalışmak ve yapay zekâ ajanları için. Terminal'e yapıştır; Mac parolanı sorar:

```bash
curl -fL -o /tmp/Blocks.pkg https://github.com/kursatkaankara/blocks/releases/latest/download/Blocks-macOS.pkg && sudo installer -pkg /tmp/Blocks.pkg -target /
```

Her iki paketi de [Releases](https://github.com/kursatkaankara/blocks/releases/latest) sayfasından indirip çift tıklayarak kurabilirsin. Apple'a kayıtlı bir geliştirici kimliğiyle imzalı olmadıkları için macOS ilk açılışta engeller: uyarıyı kapat, **Sistem Ayarları → Gizlilik ve Güvenlik** sayfasındaki **Yine de Aç** düğmesine bas.

Kurulum `blocks` komutunu ve yerel derleme için gerekenleri (yüklü değilse Rust ve Apple komut satırı araçları) kurar. Paketler, `main` dalındaki her değişiklikte GitHub tarafından yeniden oluşturulur; güncellemek için aynı adımları tekrarla. Daha önce `cargo install` ile kurduysan eski komut öne geçebilir; onu `cargo uninstall blocks-lang` ile kaldır. Blocks'u tamamen kaldırmak için: `sudo rm -rf /usr/local/blocks /usr/local/bin/blocks`.

### Kaynaktan

`cargo build --release` yeterlidir; harici bağımlılık yoktur. `build` ve `run --native` için `rustc` gerekir.

```bash
./target/release/blocks verify examples/02_agent_task_router.blk --strict
./target/release/blocks run examples/02_agent_task_router.blk
./target/release/blocks run examples/02_agent_task_router.blk --native
./target/release/blocks build examples/03_prime_benchmark.blk -o prime_bench

./target/release/blocks map examples/02_agent_task_router.blk
./target/release/blocks inspect examples/02_agent_task_router.blk fn:charge_budget
./target/release/blocks audit examples/02_agent_task_router.blk
```

Bütün komutlar için `blocks --help`.

### Ajanlara araç olarak bağlama

`blocks mcp`, komutları Model Context Protocol araçları olarak sunar (`guide`, `map`, `inspect`, `patch`, `verify`, `fix`, `audit`):

```json
{
  "mcpServers": {
    "blocks": { "command": "/tam/yol/blocks", "args": ["mcp"] }
  }
}
```

---

## Performans

`./benchmarks/run_benchmark.sh` (1.000.000'a kadar asal eleme ve 300.000 Collatz toplamı), bulut ortamında üç çalıştırmanın ortancası:

| Ortam | Süre |
| :--- | ---: |
| Python 3 | 2199 ms |
| Blocks, yerel derleme | 67 ms |
| Elle yazılmış Rust (`-O`) | 43 ms |

Blocks'un Rust'tan yavaş kalmasının nedeni her tam sayı işleminde taşma denetimi yapmasıdır; Rust'ın `-O` derlemesi taşmayı sessizce sarar. VM ise test ve doğrulama içindir: aynı iş VM'de yaklaşık 8 saniye sürer.

---

## Depo Yapısı

| Yol | Görev |
| :--- | :--- |
| `src/lexer.rs`, `src/parser.rs`, `src/ast.rs` | Hatalardan toparlanan ayrıştırıcı |
| `src/checker.rs`, `src/patterns.rs`, `src/builtins.rs` | Tip çıkarımı, güvenlik kuralları, kalıpların eksiksizliği, hazır fonksiyonlar |
| `src/hints.rs`, `src/fix.rs` | Düzeltme önerileri ve kendiliğinden onarım |
| `src/interp.rs`, `src/world.rs` | VM: sınırlar, kapsam ölçümü, çalışma zamanı hataları; testlerin simüle dünyası |
| `src/fuzz.rs`, `src/pin.rs` | Üretilmiş girdiler; testlerin fark etmediği değişiklikler |
| `src/verify.rs`, `src/patch.rs`, `src/mcp.rs` | Doğrulama raporu, atomik yama, MCP sunucusu |
| `src/codegen_rust.rs`, `src/runtime_prelude.rs` | Yerel derleme |
| `src/agent.rs`, `src/fmt.rs`, `src/guide.md` | `map`, `inspect`, `audit`; biçimlendirici; dil kılavuzu |
| `tests/` | Hata sınıfları, tipik yazım hataları (`slips.txt`), biçimlendirme, ajan döngüsü ve VM ile yerel derlemenin eşdeğerliği |
| `examples/`, `benchmarks/` | Örnekler ve hız karşılaştırması |
| `editor/` | Blocks Editor (Swift, AppKit) ve gerçek pencereleri süren testleri |
| `packaging/macos/`, `.github/workflows/` | Mac kurulum paketleri ve her değişiklikte yeniden oluşturulmaları |
