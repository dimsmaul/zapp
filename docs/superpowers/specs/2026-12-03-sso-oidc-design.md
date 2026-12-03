# Desain: login SSO (OIDC, misalnya Keycloak)

Catatan untuk tim Zapp. Status: **sudah diimplementasikan** (backend dan web; rencana: [../plans/2026-12-03-sso-oidc.md](../plans/2026-12-03-sso-oidc.md), panduan admin: [../../sso.md](../../sso.md)). Tanggal: 3 Desember 2026.

## Kenapa

Zapp open-source dan bisa di-self-host. Supaya bisa dipakai di perusahaan, login harus bisa lewat SSO milik perusahaan (biasanya Keycloak), bukan akun Zapp tersendiri. Satu instance memilih salah satu cara login: bawaan atau SSO.

## Keputusan Dimas

- **SSO menggantikan login bawaan.** Kalau env SSO terisi, login email/password dan register **mati**. Tidak ada mode campuran.
- **Cakupan sekarang: backend, web, dan extension.** Ketiganya harus bisa dipakai dengan SSO.
- **Desktop diabaikan dulu.** Repo-nya masih private, dan desktop punya dua masalah sendiri (lihat "Di luar cakupan").
- **Verifikasi email jadi proyek terpisah,** dikerjakan setelah ini.
- **User berasal dari SSO, jadi tidak ada undangan.** Setiap user SSO otomatis masuk satu workspace perusahaan, dengan role dari role Keycloak. Pemetaan grup Keycloak ke banyak workspace menyusul kalau dibutuhkan (opsi C).
- **Email dari penyedia SSO dipercaya,** karena perusahaan yang mengelola identitasnya.
- **User SSO tetap boleh membuat workspace lain sendiri,** sama seperti sekarang.

## Tujuan

1. Admin mengisi beberapa env, restart server, dan semua login berjalan lewat penyedia SSO.
2. Web menampilkan satu tombol "Sign in with &lt;nama&gt;" dan tidak lagi menampilkan form email/password.
3. Extension tetap terhubung lewat halaman login web, tanpa perubahan di extension.
4. Token agent (PAT), MCP, dan share link tetap berfungsi. Undangan workspace digantikan oleh keanggotaan otomatis dari SSO.
5. Kalau env SSO tidak diisi, tidak ada yang berubah dari sekarang.

## Bukan tujuan (sekarang)

- Desktop app (lihat "Di luar cakupan").
- Verifikasi email dan pengiriman email.
- Memetakan grup Keycloak ke banyak workspace (yang ada sekarang: satu workspace perusahaan, role dari satu role Keycloak).
- SAML, SCIM, logout ke Keycloak (RP-initiated logout), dan banyak penyedia SSO sekaligus.

## Anti-tujuan (dianggap gagal walau jalan)

- Client secret atau token Keycloak sampai ke browser.
- Orang bisa mengambil alih akun orang lain hanya dengan mengatur email di penyedia SSO.
- Tombol login bisa dipakai sebagai open redirect ke situs lain.
- Admin yang tidak mengisi env SSO merasakan perubahan apa pun.

## Cara yang dipertimbangkan

| Cara | Ringkasnya | Kenapa |
| --- | --- | --- |
| **A. Server Zapp jadi client OIDC (dipilih)** | Server me-redirect ke penyedia SSO, menerima callback, memverifikasi ID token, membuat session, lalu kembali ke web dengan kode sekali pakai. | Secret tetap di server; satu tempat untuk semua logika; extension ikut otomatis karena login lewat web. |
| B. Web (SPA) yang menjalankan OIDC | Browser menjalankan PKCE lalu mengirim ID token ke server untuk diverifikasi. | Token lewat browser dan konfigurasi terpecah di dua tempat. |
| C. Reverse proxy (oauth2-proxy) | Proxy di depan Zapp yang mengurus login. | Tidak menyatu dengan session, PAT/MCP, dan extension; deployment lebih rumit. |

Cara A dipilih Claude karena Dimas fokus ke hasil. Cara ini standar untuk app self-hosted, dan tidak terikat ke Keycloak: semua penyedia OIDC (Authentik, Okta, Azure AD, Google Workspace) bisa dipakai.

## Desain

### Konfigurasi (env server)

| Variabel | Wajib | Isi |
| --- | --- | --- |
| `ZAPP_OIDC_ISSUER` | ya | URL issuer, misalnya `https://sso.perusahaan.co.id/realms/zapp`. Kalau diisi, SSO aktif dan login bawaan mati. |
| `ZAPP_OIDC_CLIENT_ID` | ya | Client ID di Keycloak (confidential client). |
| `ZAPP_OIDC_CLIENT_SECRET` | ya | Client secret. Tidak pernah keluar dari server. |
| `ZAPP_OIDC_NAME` | tidak | Nama di tombol, misalnya `Keycloak` atau `Perusahaan SSO`. Default `SSO`. |
| `ZAPP_OIDC_SCOPES` | tidak | Default `openid email profile`. |
| `ZAPP_OIDC_WORKSPACE` | tidak | Nama workspace perusahaan yang otomatis diikuti semua user SSO. Dibuat saat login SSO pertama kalau belum ada. Default `ZAPP_OIDC_NAME`. |
| `ZAPP_OIDC_ADMIN_ROLE` | tidak | Role Keycloak (realm atau client role) yang menjadikan user admin workspace itu. Default `zapp-admin`. User lain menjadi member. |

Kalau `ZAPP_OIDC_ISSUER` diisi tapi variabel wajib lain kosong, server **gagal start** dengan pesan jelas, tidak diam-diam jatuh ke login bawaan.

Redirect URI yang didaftarkan di Keycloak: `{ZAPP_WEB_ORIGIN}/api/v1/auth/sso/callback`. Ini memakai alamat web karena nginx dan Vercel meneruskan `/api/*` ke server, jadi tidak perlu env alamat publik baru.

### Alur login

```
web /login (?ref=extension&state=… kalau dari extension)
  → GET /api/v1/auth/sso/start?return=/login?ref=extension&state=…
      server: buat state, nonce, PKCE verifier; simpan (10 menit) bersama return
  → 302 ke Keycloak /authorize (code + PKCE + state + nonce)
  → user login di Keycloak
  → GET /api/v1/auth/sso/callback?code&state
      server: cocokkan state (sekali pakai), tukar code (+ verifier + secret),
              verifikasi ID token (tanda tangan JWKS, iss, aud, exp, nonce),
              cari atau buat user, buat session biasa,
              buat kode tukar sekali pakai (60 detik)
  → 302 ke web /login/sso?code=…&return=…
  → web: POST /api/v1/auth/sso/exchange { code } → session (format sama dengan login biasa)
  → web simpan session, buka `return`
  → halaman /login dengan ref=extension melihat sudah login → alur extension yang sudah ada berjalan
```

- **Kode tukar, bukan token di URL:** session token tidak pernah muncul di URL, riwayat browser, atau log proxy.
- **`return` hanya boleh path relatif** yang diawali `/` (bukan `//`), supaya tidak bisa dipakai sebagai open redirect.
- **Gagal di tengah jalan** (state kedaluwarsa, user membatalkan di Keycloak, verifikasi gagal): redirect ke `/login?error=…` dengan pesan yang bisa dibaca.

### User dan akun

- User SSO disimpan di `users` seperti biasa, tanpa `passwordHash`, ditambah `sso: { issuer, subject }`. Index unik untuk pasangan itu (partial, hanya dokumen yang punya `sso`).
- Urutan pencarian saat login:
  1. Berdasarkan `issuer` + `sub`.
  2. Kalau tidak ketemu: berdasarkan email (email dari penyedia SSO dipercaya, keputusan Dimas). Akun yang ketemu disambungkan ke SSO, dan **password lamanya dihapus**, supaya tidak bisa dipakai lagi kalau SSO dimatikan.
  3. Kalau tetap tidak ketemu: buat user baru (email, nama dari klaim `name`).
- Akun yang ditemukan lewat email tapi **sudah tersambung ke `issuer`+`sub` lain**: login ditolak dengan pesan jelas. Akun tidak pernah dipindah diam-diam ke identitas baru; admin memutus sambungannya secara manual.
- **Email di Zapp mengikuti penyedia SSO setiap login.** Kalau email baru sudah dipakai akun lain, email lama dipertahankan dan kejadian itu dicatat di log.
- **Setiap login, user dipastikan menjadi anggota workspace perusahaan** (`ZAPP_OIDC_WORKSPACE`), dengan role admin kalau punya role `ZAPP_OIDC_ADMIN_ROLE`, dan member kalau tidak. Role disinkronkan setiap login. Owner workspace tidak diturunkan.
- Mematikan SSO setelah ada user SSO tidak didukung: user SSO tidak punya password.

### Undangan saat SSO aktif

- Endpoint undangan workspace membalas `403` dengan kode `INVITES_DISABLED`, dan web menyembunyikan UI undangan. Siapa yang boleh masuk diatur di penyedia SSO.
- Panduan admin wajib mengingatkan: **matikan opsi user boleh mengubah email sendiri di Keycloak.** Kalau tidak, user bisa memakai email orang lain dan mengambil alih akunnya di Zapp.

### Saat SSO aktif

- `POST /api/v1/auth/register` dan `POST /api/v1/auth/login` membalas `403` dengan kode `PASSWORD_SIGN_IN_DISABLED`.
- `GET /api/v1/config` menambahkan `auth: { password: false, sso: { name } }`. Saat SSO mati: `auth: { password: true, sso: null }`. Web dan extension membaca ini.
- Session, `extension-session`, PAT, MCP, dan share link tidak berubah. Undangan dimatikan (lihat "Undangan saat SSO aktif").
- Logout hanya menghapus session Zapp. Session di Keycloak tetap ada (logout ke Keycloak di luar cakupan).

### Web

- Halaman login membaca `/api/v1/config`. Saat SSO aktif: tampilkan tombol SSO saja; form, link register, dan teks "create an account" disembunyikan.
- Route baru `/login/sso` menukar `code`, menyimpan session, lalu membuka `return`.
- Pesan error dari `?error=` ditampilkan di halaman login.

### Extension

- Tidak ada perubahan kode yang diharapkan. Extension membuka halaman login web dengan `ref=extension&state=…`, dan nilai itu ikut terbawa lewat parameter `return`.
- Perlu dites manual: connect extension ke server yang SSO-nya aktif.

## Di luar cakupan: desktop

Dicatat supaya tidak hilang:

1. **Redirect SSO tidak bisa kembali ke `tauri://localhost`.** Rencana nanti: desktop membuka halaman login web di browser default, lalu web mengembalikan ke `zapp://auth?code=…` (kode sekali pakai yang sama dengan alur di atas), dan desktop menukarnya. Pola ini standar untuk app native (RFC 8252). Desktop tidak perlu tahu soal SSO.
2. **Alamat server ditanam saat build (`VITE_API_ORIGIN`).** Installer hanya bisa ke satu server, jadi perusahaan yang self-host tidak bisa memakai installer umum. Rencana nanti: alamat server diisi saat pertama kali app dibuka.

## Panggilan Claude (bisa dikoreksi)

- Cara A (server sebagai client OIDC).
- Nama env `ZAPP_OIDC_WORKSPACE` dan `ZAPP_OIDC_ADMIN_ROLE` beserta default-nya; role disinkronkan setiap login dan owner tidak diturunkan.
- Akun yang sudah tersambung ke identitas lain: login ditolak.
- Password lama dihapus saat akun disambungkan ke SSO.
- Email mengikuti penyedia SSO; kalau bentrok, email lama dipertahankan.
- Undangan dimatikan (`INVITES_DISABLED`) saat SSO aktif.
- Redirect URI memakai `ZAPP_WEB_ORIGIN` + `/api/...`, tanpa env baru.
- Konfigurasi SSO yang setengah terisi membuat server gagal start.

## Untuk builder

- Library OIDC di Rust (misalnya crate `openidconnect`, atau `reqwest` + verifikasi JWT manual) dipilih saat membuat rencana; yang penting: discovery, PKCE, nonce, verifikasi tanda tangan dan klaim, cache JWKS.
- Penyimpanan state login dan kode tukar sekali pakai (collection dengan TTL) ditambahkan di migration baru.
- Test: alur penuh dengan penyedia OIDC tiruan di dalam test (discovery, JWKS, token endpoint), termasuk state salah, nonce salah, akun yang sudah tersambung ke identitas lain, sinkronisasi role admin/member, dan `return` yang mencoba open redirect. Tes manual dengan Keycloak sungguhan menyusul.
