<p align="center"><img src="docs/justcity-logo.png" alt="JustCity" width="200"></p>

# JustCity

**JustCity, Darner motoru üzerine geliştirilmiştir.**

JustCity, [Darner](https://git.gtahub.st/TrustNo1/Darner) motorunun değiştirilmiş bir sürümüdür ve
aynı lisansla (GPL-3.0-or-later) dağıtılır. Darner'ın bütün telif ve emek satırları korunur:
[LICENSE](LICENSE), [CREDITS.md](CREDITS.md).

> **Bu depoda oyun dosyası yoktur ve olmayacaktır.** JustCity yalnızca bir uyumluluk katmanıdır;
> çalışması için oyunun **kendi yasal kopyanın** Xbox Series klasörü gerekir
> (`game_scarlett_master.exe` dosyasının olduğu klasör). Oyun dosyası, anahtar ya da bunlara giden
> bağlantı istemeyin ve paylaşmayın.

Destek olmak istersen: <https://buymeacoffee.com/justnowaaac>

## Ne yapar

- **Başlatıcı:** `JustCity.exe`'ye çift tıklayınca önce başlatıcı açılır. Ana grafik ayarları
  buradan değişir, seçtiğin ayarlar ve donanımın için kabaca bir FPS tahmini gösterir.
- **Oyun hazırlığı:** "Hazırla" butonu oyunun shader'larını çevirir ve pipeline'larını derler; bir
  kere yapılır, oyun içi takılmaları azaltır. Hazırlamadan "OYNA"ya basarsan önce uyarır.
- **Hazır ayarlar:** RTX 4050 6 GB üzerinde denenmiş bir ayar setiyle açılır (aşağıda).
- **Türkçe menü:** Oyunun içinde **F1** ile açılan ayar menüsü Türkçedir ve bütün ayarları içerir.

## Gerekenler

- Windows 10 ya da 11 (64 bit), AVX2 destekli işlemci
- 32 GB RAM önerilir, oyun SSD'de olmalı
- NVIDIA GeForce RTX ekran kartı ve güncel sürücü (RTX 20 ve sonrası; frame generation için RTX 40
  ve sonrası). AMD ve Intel kartlarda açılabilir ama denenmedi.
- Oyunun kendi kopyanın klasörü

## Kurulum

1. `JustCity.exe`'yi bu deponun **Releases** sayfasından indir (ya da aşağıdaki gibi kaynaktan derle).
2. Dosyayı oyun klasörüne, `game_scarlett_master.exe`'nin yanına koy.
   Başka bir klasörde tutmak istersen yanına `oyun-yolu.txt` adlı bir dosya aç ve ilk satırına
   `game_scarlett_master.exe`'nin tam yolunu yaz.
3. `JustCity.exe`'ye çift tıkla. Windows "yayıncı bilinmiyor" derse: "Ek bilgi" → "Yine de çalıştır"
   (dosya imzalı değil).
4. Başlatıcıda **Hazırla**'ya bas. Oyun bu bilgisayarda hiç açılmadıysa ilk hazırlık kısadır;
   oyunu bir kere açıp kapattıktan sonra tekrar **Hazırla**'ya basınca tam hazırlık yapılır
   (uzun sürebilir, bir kere yapılır).
5. **OYNA**.

İlk açılışta NVIDIA'nın DLSS ve frame generation dosyalarını (yaklaşık 70 MB) NVIDIA'nın kendi
GitHub'ından indirmek isteyip istemediğini bir kere sorar. Bu dosyalar NVIDIA'nındır, bu programın
parçası değildir; hayır dersen oyun yine çalışır.

## Ayarlar

Başlangıç ayarları (başlatıcıdan ya da oyunda F1 ile değişir): Hızlı profil (Series S görüntüsü),
sahne 1280x720, DLSS Kalite ile 2560x1440'a, orta doku, frame generation 2x (kart destekliyorsa),
keskinlik 0.5, klavye ve fare açık, oyunun kendi ayrıntı ayarları en hafif değerlerinde.

Ayarlar, kayıtlar, önbellek ve günlükler `%LOCALAPPDATA%\JustCity` klasöründedir. Başka bir klasör
istersen `JustCity.exe`'nin yanına `ev-klasoru.txt` açıp ilk satırına klasörün yolunu yaz
(ya da `DARNER_HOME` değişkenini ayarla). Ayar dosyası `justcity-settings.txt`, oyun günlükleri
`logs\justcity-play-<tarih>-<saat>-<numara>.log`.

### F1 menüsü

Oyunun içinde **F1** bütün ayarları açar; her satırın altında ne yaptığı yazar. Sayfalar:

| Sayfa | İçinde ne var |
|---|---|
| GÖRÜNTÜ | Grafik profili, çözünürlük, DLSS, keskinlik, FPS sınırı |
| AYDINLATMA | Işın izleme ve ortam ışığı |
| BELLEK | Doku kalitesi ve ekran kartı belleği sınırı |
| KARE ÜRETİMİ | Frame generation ve türü |
| EKRAN VE BİLGİ | Ekran seçenekleri, FPS'i neyin sınırladığı (F2) |
| İSTATİSTİK PANELİ | F3 ile açılan panelde nelerin görüneceği |
| KONTROLLER | Klavye, fare ve oyun kolu |
| ARAÇLAR | Shader hazırlama, önbelleği temizleme, kayıtlar, ayarları sıfırlama |
| GELİŞMİŞ | Deneme amaçlı anahtarlar; ne yaptığını bilmiyorsan dokunma |

Çoğu ayar oyunu yeniden başlatınca geçerli olur; menü bunu kendisi yapar. Seçtiğin bir ayarla oyun
açılmıyorsa `JustCity.exe`'yi **Shift** basılıyken başlat: o açılış için çözünürlük, ışın izleme,
frame generation ve doku kalitesi varsayılana döner, F1'den düzeltirsin.

Kodun içinde motor kendi adlarını korur (`darner-*` paketleri, `DARNER_*` anahtarları).

## Kaynaktan derleme

[Rust](https://rustup.rs) (sürüm depoda sabitlenmiştir) ve "C++ ile masaüstü geliştirme" seçili
Visual Studio Build Tools gerekir.

```powershell
git clone https://github.com/JustNowaa/JustCity.git
cd JustCity
cargo build --locked --release -p darner
```

Çıkan dosya `target\release\darner.exe`'dir; adını `JustCity.exe` yapıp oyun klasörüne koy.

## Sorun bildirirken

Ekran kartını, Windows sürümünü ve son oyun günlüğünü (`logs` klasöründeki en yeni
`justcity-play-...log`) ekle. Günlükte kişisel yol adları olabilir, paylaşmadan önce bak.

## Teşekkür ve lisans

JustCity, TrustNo1 ve katkıda bulunanların **Darner** motoru üzerine kuruludur; asıl iş onlarındır.
Bütün katkılar ve kullanılan projeler: [CREDITS.md](CREDITS.md).

GPL-3.0-or-later: [LICENSE](LICENSE). JustCity'nin Darner'a göre değişiklikleri bu deponun commit
geçmişindedir.

---

**English, in short:** JustCity is a modified version of the
[Darner](https://git.gtahub.st/TrustNo1/Darner) engine (GPL-3.0-or-later), with a launcher (picture
settings, a rough frame rate guess, preparing shaders and pipelines before play), Turkish menus and
one tested set of starting settings. It contains no game files: you need your own legal copy of the
title's Xbox Series folder.
