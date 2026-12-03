# Rencana: Zapp untuk mobile

Catatan internal untuk tim Zapp. Status: **ide, belum divalidasi**. Tanggal: 3 Desember 2026.

Terkait: [plan-agent-proof.md](plan-agent-proof.md). Rencana mobile ini dibangun di atas reporter Playwright dan format laporan yang sama.

## Intinya

Ada dua kebutuhan yang berbeda:

1. **Melihat dan mengelola laporan dari HP**: membuka laporan, komentar, assign, notifikasi.
2. **Merekam bug di mobile**: video, log, dan network dari aplikasi atau situs yang sedang dites, baik oleh manusia maupun oleh agent AI.

Kebutuhan kedua yang bernilai. Kebutuhan pertama hanya pelengkap.

## Batasan yang menentukan desain

- **Aplikasi tidak bisa melihat aplikasi lain.** iOS dan Android mengisolasi setiap aplikasi (sandbox). Aplikasi "Zapp recorder" yang berdiri sendiri hanya bisa merekam layar, tanpa console dan network dari aplikasi yang dites. Padahal console dan network adalah yang membuat laporan Zapp lebih berguna dari sekadar video layar.
- **Merekam seluruh layar butuh kode native.** iOS memakai ReplayKit Broadcast Upload Extension, Android memakai MediaProjection. Di Expo artinya dev build dengan config plugin, tidak bisa di Expo Go.
- **Playwright tidak bisa mengendalikan aplikasi native.** Dukungan Android-nya (`_android`, masih eksperimental) hanya untuk Chrome dan WebView lewat ADB. Untuk iOS hanya ada emulasi Safari di komputer, tanpa dukungan perangkat asli.
- **UI web tidak bisa dipakai ulang di React Native.** Web memakai shadcn dan Radix, yang bergantung pada DOM. Aplikasi Expo akan menjadi codebase UI ketiga setelah web dan desktop.

## Opsi

| Opsi | Cara kerja | Yang didapat | Biaya |
|---|---|---|---|
| A. Web responsif / PWA | Halaman laporan dan inspector network dibuat responsif dan bisa dipasang di HP | Melihat laporan di HP, web push | Kecil, beberapa hari |
| B. Agent + perangkat di jaringan lokal | Agent di komputer mengendalikan HP lewat Appium, Maestro, atau MCP mobile. Zapp merekam layar dan log dari komputer, lalu membuat laporan | Bukti tes otomatis di mobile: video, log, dan network lewat proxy | Sedang, setelah reporter Playwright |
| C. Aplikasi Expo | Aplikasi untuk melihat laporan, komentar, dan notifikasi. Bisa ditambah rekam layar dengan modul native | Pengalaman mobile penuh, push notification | Besar, codebase UI ketiga |
| D. SDK React Native (`@zapp/react-native`) | Dipasang di dalam aplikasi yang dites. Membungkus `fetch`/XHR dan `console`, mengambil screenshot, lalu upload ke API yang sama | Console dan network dari aplikasi native, setara dengan extension | Besar, satu SDK per platform plus urusan privasi |

## Detail opsi B (agent + perangkat)

Opsi ini yang paling cocok dengan arah "agent testing as proof".

- **Kontrol perangkat**
  - Android: ADB lewat Wi-Fi (wireless debugging).
  - iOS: simulator dulu. Perangkat asli butuh Mac, Xcode, dan WebDriverAgent (Appium XCUITest), dan itu repot.
- **Penggerak tes**
  - Appium (WebDriver, iOS dan Android).
  - Maestro (alur YAML).
  - Server MCP mobile, supaya agent bisa langsung mengendalikan simulator atau perangkat. Kematangannya belum dicek.
- **Bahan laporan**

  | Data | Android | iOS simulator |
  |---|---|---|
  | Video | `adb screenrecord` | `xcrun simctl io <device> recordVideo` |
  | Log | `adb logcat` | log simulator |
  | Network | proxy di komputer (misalnya mitmproxy) atau SDK opsi D | sama |

- **Upload** memakai route yang sudah ada (`upload-sessions`, `PUT .../upload/{capture|debugger}`, `finalize`), dengan format event yang sama (`action`, `console`, `network`). Laporannya tampil di player yang sama dengan laporan dari extension.
- **Login** memakai token yang sama dengan reporter Playwright, yaitu token berscope `capture:write`. Saat ini personal access token hanya bisa dipakai untuk MCP baca saja, jadi scope ini harus dibuat dulu.

## Urutan pembangunan

Tiap langkah dianggap selesai kalau kriteria di bawahnya terpenuhi.

1. **Rapikan capture di web dan bangun reporter Playwright** (lihat plan-agent-proof.md).
   Selesai kalau: satu perintah di CI menghasilkan laporan Zapp.
2. **Opsi A: web responsif.**
   Selesai kalau: laporan, inspector network, dan komentar bisa dipakai di layar 400px.
3. **Opsi B: Android lewat agent.**
   Selesai kalau: agent di komputer menjalankan satu alur di HP Android lewat Wi-Fi, dan hasilnya satu laporan Zapp lengkap dengan video dan logcat.
4. **Opsi B: iOS simulator.**
   Selesai kalau: langkah 3 berhasil juga di simulator iOS.
5. **Opsi C: aplikasi Expo.** Dikerjakan hanya kalau push notification atau pengalaman native memang diminta.
6. **Opsi D: SDK React Native.** Dikerjakan hanya kalau ada tim yang ingin console dan network dari aplikasinya sendiri.

## Risiko

- Opsi C dan D menambah codebase yang harus dirawat. Aplikasi desktop saja sudah perlu disinkronkan manual dengan web.
- SDK yang terpasang di aplikasi pengguna berarti merekam data mereka. Redaksi, persetujuan pengguna, dan aturan app store perlu dipikirkan sejak awal.
- Merekam layar dan log menghasilkan file besar. Batas upload sekarang 100 MiB untuk video dan 10 MiB untuk data debugger.
- Proxy untuk network di HTTPS butuh sertifikat CA terpasang di perangkat, dan aplikasi yang memakai certificate pinning tidak bisa dibaca.

## Validasi sebelum membangun banyak

- Tanyakan ke tim yang dihubungi untuk plan-agent-proof: apakah mereka menguji aplikasi mobile native, mobile web, atau keduanya?
- Prototipe langkah 3 dengan satu HP Android dan skrip sederhana (`adb screenrecord` + `logcat` → upload) sebelum memilih antara Appium, Maestro, atau MCP mobile.

## Pertanyaan terbuka

- Target pertama aplikasi native atau mobile web?
- Android atau iOS dulu?
- Penggerak tes: Appium, Maestro, atau MCP mobile?
- Apakah aplikasi Expo perlu ada, atau web responsif sudah cukup?
- Siapa yang memasang SDK (opsi D), dan bagaimana persetujuan perekaman di aplikasi mereka?
