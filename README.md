# Blocks (`.blk`)

**Yapay Zekâ Ajanları için Tasarlanmış, İnsanlar için Kusursuz Okunabilirlikte, Rust Hızında ve Güvenliğinde Derlenen Programlama Dili.**

---

## Neden Yeni Bir Programlama Dili?

Mevcut programlama dilleri insan daktilosu çağı için tasarlandı; yapay zekâ ajanlarının (LLM) kod ürettiği ve insanların bu kodu denetlediği yeni çağda ise üç kritik darboğaz üretiyorlar:

1. **Python'un Girinti (Indentation) Kırılganlığı ve Gizli Yan Etkileri:** Boşluk duyarlı sözdizimi, AI ajanları yama (patch) uygularken 2 boşlukluk kaymayla sessiz mantık hatalarına yol açar. Dinamik tipler ve gizli I/O çağrıları yüzünden bir fonksiyonun ne yaptığını anlamak için tüm depoyu bağlama (context) yüklemek gerekir.
2. **Rust'ın Sözdizimsel Gürültüsü ve Borrow-Checker Döngüleri:** `<'a, 'b>`, `Pin<Box<dyn ...>>`, `::<>` (turbofish) ve noktalı virgül/parantez yığınları token bütçesini tüketir, ajanları çok turlu derleyici hatası döngülerine sokar.
3. **Satır Numarası Tabanlı Kırılgan Düzenleme:** Dosyalar anlamsız metin satırları olarak düzenlenir; bir fonksiyon değiştiğinde satır numaraları kayar ve doğrulama sonradan yapılır.

**Blocks (`.blk`)**, temel yapı taşını metin dosyası olmaktan çıkarıp **adreslenebilir, kendi sözleşmesini taşıyan, yetenek-güvenli Anlamsal Blok (Semantic Block)** haline getirir.

---

## Bir Bakışta Blocks

```blocks
module finance.ledger

type Summary
    intent "Pozitif işlemlerin istatistiksel özeti"
    count: Int
    total: Int
    mean: Float
end

fn summarize(raw: List[Int]) -> Summary ! Str
    intent "Pozitif değerleri filtreler; adet, toplam ve ortalamayı hesaplar"
    require len(raw) > 0 else "girdi listesi boş olamaz"
    ensure result.count > 0
    ensure result.total >= result.count

    let positives = raw |> filter(|x| x > 0)
    if is_empty(positives)
        return err "pozitif değer bulunamadı"
    end

    let total = positives |> sum()
    let count = len(positives)
    let mean = to_float(total) / to_float(count)

    return ok Summary(count: count, total: total, mean: mean)
end

fn main() uses io
    match summarize([12, -4, 25, 0, 38, 45])
        case ok(s) => println("Adet=${s.count}, Toplam=${s.total}, Ortalama=${s.mean}")
        case err(e) => println("Hata: ${e}")
    end
end

test "summarize_dogrulama"
    assert_eq(summarize([]), err "girdi listesi boş olamaz")
    assert is_ok(summarize([10, 20, 30]))
end
```

---

## Blocks'un 6 Temel İnovasyonu

### 1. Sıfır Girinti Kırılganlığı + Python Okunabilirliği
- Süslü parantez `{}` veya noktalı virgül `;` yoktur; her blok açıkça `end` ile kapanır. AI ajanı düz (girintisiz) token üretse bile AST **%100 belirsizliksiz** ayrıştırılır ve `blocks fmt` tek bir kanonik biçime dönüştürür.
- Mantıksal operatörler Python gibi `and`, `or`, `not` kelimeleridir; böylece `!` sembolü yalnızca hata döndürebilen tipler (`T ! E`) için ayrılmıştır.
- İç içe parantez yığınları (`f(g(h(x)))`) yerine soldan sağa veri boru hatları (`|>`) kullanılır.

### 2. Lifetime (`'a`) Olmadan Rust Güvenliği: *Ayrık `inout` Sahiplik Modeli*
- Değişkenler ve parametreler varsayılan olarak **salt-okunur ödünç alınır (`let`)** — kopyalama maliyeti olmadan (`&T`) geçirilir.
- Yerinde (in-place) değişim gerekiyorsa **hem fonksiyon tanımında hem de çağrı noktasında** `inout` yazılması zorunludur:
  ```blocks
  mut items = [1, 2]
  push(inout items, 3)
  ```
- **Ayrıklık Yasası (`E_ALIAS_INOUT`):** Derleyici, `inout` olarak verilen bir değişkenin aynı çağrıdaki başka bir argümanla takma ad (alias) oluşturmasını derleme zamanında reddeder. Çöp toplayıcıya (GC) ihtiyaç duymadan veri yarışlarını ve bellek hatalarını önler.

### 3. Sıfır Gizli Yetki (Zero Ambient Authority — `uses`)
- Blocks'ta **tüm fonksiyonlar varsayılan olarak %100 saf (pure) ve deterministiktir**.
- Bir fonksiyonun konsola yazması (`uses io`), dosya okuması (`uses fs.read`), dosya yazması (`uses fs.write`), ortam değişkeni okuması (`uses env`), saate erişmesi (`uses time`) veya rastgele sayı üretmesi (`uses rand`) için bu yeteneği imzasında beyan etmesi şarttır.
- Bir insan denetçi, AI ajanının yazdığı 5.000 satırlık kodu satır satır okumak yerine `blocks audit` komutuyla hangi bloğun hangi dış yetkiye sahip olduğunu 1 saniyede görür.

### 4. Birinci Sınıf Sözleşmeler (`intent`, `require`, `ensure`) ve Satır İçi `test`
- Dokümantasyon ölü yorum satırı değildir; `intent "..."` doğrudan AST düğümüdür.
- `require <koşul> else <hata>` ön koşulları otomatik doğrular (`T ! E` fonksiyonlarda doğrudan `err` döndürür).
- `ensure <koşul>` son koşulları (`result` üzerinden) her dönüş yolunda çalışma zamanında ve testlerde garanti altına alır.

### 5. `null` ve İstisna (Exception) Yoktur
- Opsiyonel değerler için `T?` (`some x`, `none`) ve hata yönetimi için `T ! E` (`ok x`, `err e` ve Rust tarzı `?` erken dönüş operatörü) yerleşiktir.
- Cebirsel veri tipleri (`enum`) üzerinde `match` ifadeleri derleme zamanında **eksiksizlik (exhaustiveness)** kontrolünden geçer.

### 6. AI Ajanlarına Özel Semantik Araç Zinciri (`map`, `inspect`, `patch`, `--json`)
- **`blocks map`**: Dosyanın tamamını okumadan tüm blok kimliklerini (`fn:summarize`, `type:Summary`), 64-bit anlamsal özetlerini (hash), yeteneklerini ve sözleşmelerini **~%60–80 daha az token** ile çıkarır.
- **`blocks inspect`**: Tek bir bloğu, yalnızca bağımlı olduğu üst tipler/imzalar ve onu test eden `test` bloklarıyla birlikte dilimler.
- **`blocks patch`**: Satır numarasına dokunmadan `fn:summarize` kimliğiyle bloğu günceller; otomatik biçimlendirir, tip/yetenek kontrolü yapar ve tüm `test` bloklarını koşturur. **Herhangi bir kontrol veya test başarısız olursa dosyayı atomik olarak geri alır (rollback)** ve ajana yapılandırılmış JSON `fix_hint` döndürür.

---

## Gerçek Performans: Python 3.12 vs Blocks Native vs Rust

Blocks çift katmanlı bir çalışma mimarisine sahiptir:
1. **Anlık Sanal Makine (`blocks run` / `blocks test`):** Mikrosaniyeler içinde sözleşme ve birim testi doğrulaması.
2. **Yerel Makine Kodu Derleyicisi (`blocks build` / `blocks run --native`):** Sıfır GC'li Rust kodu üretip `rustc -C opt-level=3` (LLVM) ile bağımsız ikili (binary) dosya derler.

`./benchmarks/run_benchmark.sh` (Eratosthenes Kalburu `N=1,000,000` + Collatz `300,000` toplamı):

| Çalışma Ortamı | Sonuç Doğrulaması | Süre | Python'a Göre Hız |
| :--- | :--- | :---: | :---: |
| **Python 3.12** | `primes=78498 \| collatz=35669725` | `4431 ms` | `1.0x` |
| **Blocks (`blocks build`)** | `primes=78498 \| collatz=35669725` | **`49 ms`** | **`~90.4x daha hızlı`** |
| **El Yazımı Rust (`rustc -O`)** | `primes=78498 \| collatz=35669725` | `48 ms` | `~92.3x daha hızlı` |

---

## Kurulum ve Kullanım

```bash
# Derleyiciyi derle
cargo build --release

# Statik tip, sahiplik (inout), yetenek (uses) ve match kontrolü
./target/release/blocks check examples/02_agent_task_router.blk

# Satır içi testleri ve sözleşmeleri (require/ensure) çalıştır
./target/release/blocks test examples/02_agent_task_router.blk

# Programı çalıştır (anlık VM veya yerel makine kodu)
./target/release/blocks run examples/02_agent_task_router.blk
./target/release/blocks run examples/02_agent_task_router.blk --native

# Bağımsız optimize edilmiş native binary üret
./target/release/blocks build examples/03_prime_benchmark.blk -o prime_bench
./prime_bench

# AI Ajan & İnsan Denetim Komutları
./target/release/blocks map examples/02_agent_task_router.blk
./target/release/blocks inspect examples/02_agent_task_router.blk fn:charge_budget
./target/release/blocks audit examples/02_agent_task_router.blk
./target/release/blocks check examples/02_agent_task_router.blk --json
```

---

## Depo Yapısı

- `src/lexer.rs` & `src/parser.rs` — Girinti kırılganlığı olmayan, dize enterpolasyonlu ve yapay zekâ hata ipuçlu ayrıştırıcı
- `src/checker.rs` — Çift yönlü tip çıkarımı, `inout` ayrıklık denetimi, geçişli `uses` yetenek güvenliği ve eksiksiz `match` analizörü
- `src/interp.rs` — Hızlı bellek-içi VM, sözleşme doğrulayıcı, çalışma zamanı yetenek kum havuzu (`--deny`) ve test koşucu
- `src/codegen_rust.rs` — Sıfır GC'li yerel makine kodu üreteci (`rustc -O` arka ucu)
- `src/fmt.rs` — Deterministik kanonik biçimlendirici ve yorum/boşluktan bağımsız 64-bit FNV-1a semantik blok özetleyici
- `src/agent.rs` — AI ajanları için `map`, `inspect`, atomik rollback destekli `patch` ve `audit` motoru
- `examples/` — Örnek Blocks programları ve çoklu dosya modül örneği (`examples/modular/`)
- `benchmarks/run_benchmark.sh` — Python 3.12 vs Blocks vs Rust hız karşılaştırması
- `docs/SPEC.md` & `AGENTS.md` — Dil spesifikasyonu ve AI ajan kullanım protokolü
