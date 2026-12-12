# Accounts setup

Kshan has no servers of its own. To publish, stream, plan shots or back up to the network, you
connect Kshan directly to your own accounts. This page explains each one, step by step.

Every secret you enter (client secrets, sign-in tokens, stream keys, API keys, NAS passwords, S3
secret keys) is stored only in the macOS Keychain, under Kshan's service name (shown in
Settings → About → Secrets). Non-secret settings such as client IDs and server URLs are kept in
`~/Library/Application Support/Kshan`. See [Where secrets are stored](#where-secrets-are-stored).

Platform consoles change often. If a menu name below no longer matches, look for the closest option;
the values Kshan needs stay the same.

- [How sign-in works](#how-sign-in-works)
- [YouTube](#youtube)
- [Instagram](#instagram)
- [X](#x)
- [Live stream keys](#live-stream-keys)
- [Anthropic API key](#anthropic-api-key)
- [NAS (SMB)](#nas-smb)
- [S3-compatible storage](#s3-compatible-storage)
- [Where secrets are stored](#where-secrets-are-stored)

## How sign-in works

Publishing uses your own developer app on each platform, so uploads go from your Mac straight to
the platform. Kshan signs in with OAuth 2.0 (authorization code with PKCE):

1. In **Settings → Publishing accounts**, paste the platform's **Client ID** (and **Client secret**
   if the platform gave you one) and click **Save**.
2. Click **Sign in…**. Kshan opens the platform's own sign-in page in your browser.
3. Approve access. The browser returns to a small local address on your Mac,
   `http://127.0.0.1:<port>/callback`, where Kshan receives the result. The port is picked anew at
   each sign-in. You have 5 minutes to finish.
4. The row shows **Signed in**. Tokens refresh on their own when they expire.

**Sign out** deletes the tokens from the Keychain.

## YouTube

You need a Google account with a YouTube channel and a Google Cloud project.

1. Open the Google Cloud console and create a project (or pick an existing one).
2. Go to **APIs & Services → Library**, find **YouTube Data API v3** and click **Enable**.
3. Go to **APIs & Services → OAuth consent screen** (also called Google Auth Platform). Choose
   **External**, fill in the app name and your email, and save.
   - Add the scope `https://www.googleapis.com/auth/youtube.upload`.
   - While the app is in **Testing**, add your own Google account under **Test users**.
4. Go to **APIs & Services → Credentials → Create credentials → OAuth client ID**.
   - Application type: **Desktop app**. Give it a name and click **Create**.
   - Desktop clients accept the loopback address Kshan uses, so you do not need to enter a
     redirect URI.
5. Copy the **Client ID** and **Client secret**.
6. In Kshan, **Settings → Publishing accounts → YouTube**: paste both, click **Save**, then
   **Sign in…** and choose your channel's Google account.

Notes:

- Google may show a "Google hasn't verified this app" warning for an app in Testing. It is your own
  app; continue to approve it.
- Google limits daily API use per project. Uploads count against that limit; if uploads fail with a
  quota error, wait a day or request more quota in the console.

## Instagram

Instagram publishing works only with an **Instagram Business or Creator account** that is linked to
a **Facebook Page**. Kshan signs in through Facebook Login for Business and publishes Reels.

1. In the Instagram app, switch your account to a professional account (Business or Creator) and
   link it to a Facebook Page you manage.
2. Open Meta for Developers and create an app. Choose the use case or type that offers
   **Facebook Login for Business** and Instagram publishing.
3. Add the **Facebook Login for Business** and **Instagram** products to the app.
4. Make sure the app can request these permissions: `instagram_basic`,
   `instagram_content_publish`, `pages_show_list` and `business_management`. While the app is in
   development mode, add your own Facebook account as an app admin, developer or tester.
5. In **App settings → Basic**, copy the **App ID** (this is the Client ID) and the **App secret**.
6. In Kshan, **Settings → Publishing accounts → Instagram**: paste the App ID as Client ID and the
   App secret as Client secret, click **Save**, then **Sign in…**.
7. On the Facebook page, pick the Page that is linked to your Instagram account and approve.

Kshan exports Instagram posts as 9:16 vertical video. Set the crop position in Edit & publish.

Note: Meta checks the redirect address against the app's settings. Kshan uses
`http://127.0.0.1:<port>/callback` with a port chosen at each sign-in. If sign-in stops with a
redirect or "URL blocked" error, see [Troubleshooting](troubleshooting.md#sign-in-fails).

## X

1. Open the X Developer Portal and create a project and an app. Posting through the API usually
   needs a paid access tier.
2. In the app's **User authentication settings**, turn on **OAuth 2.0**.
   - App permissions: **Read and write**.
   - Type of app: **Native App** (public client) or **Web App** (confidential client). Both work.
   - Callback URI / Redirect URL and Website URL: the form requires both. Kshan's callback is
     `http://127.0.0.1:<port>/callback` (see the note below).
3. Copy the **OAuth 2.0 Client ID**. If you chose a confidential client, also copy the
   **Client Secret**.
4. In Kshan, **Settings → Publishing accounts → X**: paste the Client ID (and the secret if you have
   one), click **Save**, then **Sign in…**.

Kshan asks for `tweet.read`, `tweet.write`, `users.read`, `media.write` and `offline.access`, uploads
the video in chunks and posts it with your caption.

Note: X compares the callback address with the list in your app settings. Kshan's address includes a
port chosen at each sign-in. If sign-in fails with a callback error, see
[Troubleshooting](troubleshooting.md#sign-in-fails).

## Live stream keys

Live streaming does not use the sign-ins above. It needs each platform's stream URL and stream key.
A stream key lets anyone stream to your channel, so treat it like a password.

### YouTube Live

1. Open YouTube Studio and click **Create → Go live** (the first time, YouTube may take up to 24
   hours to enable live streaming on your channel).
2. Choose **Stream** (streaming software) and copy the **Stream key**.
3. In Kshan's **Live** screen, turn on YouTube, paste the key in **YouTube stream key** and click
   **Save to Keychain**.

Kshan streams to YouTube's secure server `rtmps://a.rtmps.youtube.com:443/live2` (shown in
Settings → Live: server URLs).

### Instagram Live

Instagram gives a new stream URL and key for each broadcast.

1. On instagram.com, open **Live Producer** (Create → Live video) and set up the broadcast.
2. Copy the **Stream URL** and **Stream key**.
3. In Kshan's **Live** screen, turn on Instagram and paste both in **Instagram (this session only)**.

Kshan keeps these in memory only and forgets them when the stream stops. Paste fresh ones each time.

### X Live

1. In X Media Studio, open **Producer** and create a source of type RTMP.
2. Copy the **RTMP URL** and the **stream key**.
3. In Kshan's **Live** screen, turn on X, paste the key in **X stream key** and click
   **Save to Keychain**.

The X server URL is stored in `~/Library/Application Support/Kshan/live.json` (field `x_server`).
This version of the app has no field to type it in, so Go Live fails with "no stream URL for x"
until it is set there. With Kshan closed, set `x_server` to the RTMP URL (it must start with
`rtmp://` or `rtmps://`). Settings → Live: server URLs shows the value Kshan uses.

## Anthropic API key

Only **Shot list → Plan shots** uses it. Kshan sends the scene description you typed (text only) to
Anthropic's Claude API with your key.

1. Sign in to the Anthropic Console and set up billing for API use.
2. Go to **API keys** and create a key. Copy it (it starts with `sk-ant-`).
3. In Kshan, **Settings → AI**: paste the key and click **Save**.

**Remove** deletes the key from the Keychain. API use is billed to your Anthropic account.

## NAS (SMB)

Back up to a network share on a NAS or another computer.

1. On the NAS, create a shared folder (for example `Backups`) and a user that can write to it.
   Make sure SMB file sharing is on.
2. In Kshan, **Backup → Add NAS (SMB)…**:
   - **Name:** anything, for example "Home NAS".
   - **Share URL:** `smb://<host>/<share>/<optional sub folder>`, for example
     `smb://nas.local/Backups/GoPro`.
   - **Username** and **Password** for that share. The password goes to the Keychain.
3. Click **Add**, then **Test**.

Kshan mounts the share with macOS (or reuses it if it is already mounted in Finder) and copies into
the sub folder. While the share is mounted, its backed-up clips also appear in Library when the
camera is unplugged. The free-space check applies: the share needs room for the clips plus 2 GB.
If the NAS is offline, its clips stay pending and are copied on the next backup.

## S3-compatible storage

Any storage that speaks the S3 API works, for example Amazon S3, Backblaze B2, Cloudflare R2,
Wasabi or a self-hosted MinIO.

1. In your provider's console, create a **bucket** for the backups.
2. Create an **access key** limited to that bucket, with permission to list, read, write and delete
   objects (Kshan's Test writes, reads back and deletes a small file). Copy the **access key ID** and
   **secret key**.
3. Find the provider's **S3 endpoint URL** and **region** for the bucket. For example, Backblaze B2
   shows an endpoint like `https://s3.us-west-004.backblazeb2.com`.
4. In Kshan, **Backup → Add S3 storage…**:
   - **Name**, **Endpoint** (with `https://`), **Bucket**, **Region** (default `us-east-1`),
   - **Path prefix** (default `gopro/`; clips go under this folder in the bucket),
   - **Access key ID** and **Secret key** (the secret goes to the Keychain).
5. Click **Add**, then **Test**.

Kshan uses path-style addresses. Clips over 100 MB are uploaded in 16 MiB parts, and an interrupted
upload resumes and skips the parts already sent. Provider storage and transfer fees apply.

## Where secrets are stored

All of these live in the macOS Keychain under Kshan's service name (see Settings → About → Secrets).
To see or delete them, open **Keychain Access** and search for `kshan`.

| Secret | Entered in |
|---|---|
| YouTube, Instagram and X client secrets | Settings → Publishing accounts |
| YouTube, Instagram and X sign-in tokens (access, refresh, expiry) | Created by Sign in…, deleted by Sign out |
| YouTube and X stream keys | Live screen → Save to Keychain |
| Anthropic API key | Settings → AI |
| NAS passwords and S3 secret keys | Backup → Add NAS / Add S3 |

Not stored anywhere: the Instagram Live stream key (memory only, for one session).

Kept in plain files in `~/Library/Application Support/Kshan` (no secrets): client IDs
(`publish.json`), live platforms and server URLs (`live.json`), and destination names, paths, URLs,
user names and access key IDs (`destinations.json`).
