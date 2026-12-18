# Usage guide

Step-by-step setup for Voice Room Bot: creating the Discord bot and finding each value the **Settings** page asks for.

<p align="center">
  <img src="images/settings.png" alt="Settings page" width="420">
</p>

## 1. Create the Discord bot

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and click **New Application**. Give it any name; this is the name your bot shows in Discord.
2. Go to **Bot** in the sidebar.
3. Click **Reset Token**, confirm, and **copy the token**. This is your **Bot token**. Discord only shows it once; if you lose it, reset it again.
4. On the same page, leave the privileged gateway intents off. The bot doesn't need them.

> Treat the token like a password. Anyone who has it can control your bot. If it leaks, reset it in the portal and paste the new one into Settings.

## 2. Invite the bot to your server

1. In the Developer Portal, go to **OAuth2 → URL Generator**.
2. Under **Scopes**, tick `bot` and `applications.commands`.
3. Under **Bot Permissions**, tick **View Channels**, **Connect** and **Speak**.
4. Open the generated URL at the bottom, pick your server and click **Authorize**.

You need the *Manage Server* permission on that server to add bots.

## 3. Find your IDs

Discord IDs are long numbers. To copy them, first turn on **Developer Mode**: *User Settings → Advanced → Developer Mode*.

- **Allowed user IDs**: right-click your own name (in a member list or a message) → **Copy User ID**. To let friends control the bot too, add their IDs separated by commas, e.g. `111111111111111111, 222222222222222222`. Anyone not on this list gets *"You are not allowed to control this bot."*
- **Server ID** (optional): right-click the server icon → **Copy Server ID**. With it set, slash commands appear in that server immediately. Left blank, commands are registered globally and can take a while to show up.

## 4. Fill in Settings

| Field | What to put | |
|---|---|---|
| **Bot token** | The token from step 1. | The field stays blank after saving; that's expected. |
| **Allowed user IDs** | Your user ID, plus anyone else's (comma-separated). | Required. |
| **Server ID** | Your server's ID. | Optional. |
| **Device name** | The name the bot will have in Spotify's device list. | Up to 100 characters. Default `Discord Music Receiver`. |
| **Log level** | `info` is fine. Use `debug` when reporting a problem. | Applies after restarting the app. |

Everything here is saved in Windows Credential Manager, encrypted for your Windows account; nothing is written to a file.

Click **Save settings**, go back to **Dashboard** and click **Start bot**. On first start, Windows Firewall asks for network access: allow it on **private networks**, or Spotify won't see the receiver.

## 5. Pair Spotify and play

1. Make sure your phone or computer running Spotify is on the **same network** as the bot.
2. In Spotify, open the **device picker** (the speaker icon) and choose your device name. This pairs it; the Settings page then shows **Paired**, and it reconnects automatically next time.
3. In Discord, join a voice channel and run `/join`.
4. Press play in Spotify. Use Spotify for everything else: playlists, skip, seek, volume.
5. Run `/leave` when you're done.

To pair a different Spotify account, click **Forget** next to *Pairing* in Settings, restart the bot and select it again in Spotify.

## Running without the window

Run `voice-room-bot.exe --headless` to skip the window, for example on an always-on PC. Headless mode uses the settings saved from the app, so configure it in the window first. Press Ctrl+C to stop.
