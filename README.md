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

1. **Denetim:** Tipler, `inout` ayrıklığı, yetkiler, eksiksiz `match`, kullanılmayan sonuçlar. Bütün blokların hataları tek seferde raporlanır.
2. **Testler:** Bütün `test` blokları çalışır. Sonsuz döngü ve sonsuz özyineleme durdurulup raporlanır.
3. **Üretilmiş girdiler:** Her saf fonksiyon, `require` koşullarını sağlayan 200 girdiyle denenir. Bir çökme veya bozulan `ensure` bulunursa girdi en küçük hâline indirgenir ve hazır bir `test` bloğu olarak geri verilir.
4. **Kapsam:** Hiçbir testin çalıştırmadığı satırlar listelenir. `--strict` ile bunlar da hatadır.

Örnek: Aşağıdaki fonksiyonun hiç testi yok, ama `verify` boş listeyi kendisi bulur.

```
fn average(xs: List[Int]) -> Int
    return sum(xs) / len(xs)
end
```
```
error[T_DIV_ZERO] [in fn:average]: generated input breaks `fn:average`: `average([])` -> division by zero
```

**Neyi garanti etmez:** `ok: true`, hiçbir aşamanın hata bulamadığı anlamına gelir; matematiksel bir ispat değildir. Hiçbir testin veya sözleşmenin anlatmadığı bir davranış denetlenemez. Üretilen sayılar küçüktür; 64 bit sınırındaki taşmalar ancak çalışırken yakalanır. Bu yüzden `patch`, silinen ya da zayıflatılan test ve sözleşmeleri ayrıca bildirir.

---

## Dilin Temel Kararları

- **Bloklar `end` ile kapanır.** Girintinin anlamı yoktur; `blocks fmt` tek bir kanonik biçim üretir ve yorumları korur.
- **Değer anlamı.** Bir listeyi başka bir değişkene atamak veya fonksiyona vermek, sonradan yapılan değişikliğin öbür tarafta görünmesine yol açmaz.
- **`inout` iki uçta da yazılır:** `push(inout items, 3)`. Aynı değişken o ifadede başka yerde kullanılamaz (`E_ALIAS_INOUT`).
- **Gölgeleme yoktur.** Döngü içinde `let t = t + x` yazıp güncellemeyi kaybetmek derleme hatasıdır.
- **Gizli yan etki yoktur.** Konsol, dosya, ortam, saat ve rastgelelik `uses io`, `uses fs.read` gibi bildirimler ister. `blocks audit` kimin neye eriştiğini gösterir.
- **`null` ve istisna yoktur.** `T?` ve `T ! E` kullanılır; dönen bir hatayı görmezden gelmek derleme hatasıdır.
- **Tam sayı taşması, sıfıra bölme ve geçersiz indis** her iki arka uçta da aynı kod ve konumla durdurulur.
- **Sözleşmeler çalışır.** `require` çağıranın, `ensure` fonksiyonun sorumluluğudur; `old(x)` girişteki değeri verir.

Ayrıntılar: [docs/SPEC.md](docs/SPEC.md). Ajan talimatları: [AGENTS.md](AGENTS.md).

---

## Kurulum ve Kullanım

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
| `src/checker.rs`, `src/hints.rs`, `src/builtins.rs` | Tip çıkarımı, güvenlik kuralları, düzeltme önerileri, hazır fonksiyonlar |
| `src/interp.rs` | VM: sınırlar, kapsam ölçümü, çalışma zamanı hataları |
| `src/fuzz.rs`, `src/verify.rs`, `src/patch.rs` | Üretilmiş girdiler, doğrulama raporu, atomik yama |
| `src/codegen_rust.rs`, `src/runtime_prelude.rs` | Yerel derleme |
| `src/agent.rs`, `src/fmt.rs`, `src/guide.md` | `map`, `inspect`, `audit`; biçimlendirici; dil kılavuzu |
| `tests/` | Hata sınıfları, biçimlendirme, ajan döngüsü ve VM ile yerel derlemenin eşdeğerliği |
| `examples/`, `benchmarks/` | Örnekler ve hız karşılaştırması |
