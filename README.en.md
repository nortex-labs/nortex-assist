<p align="center">
  <img src="ui/icon.png" width="96" alt="Nortex Assist logo">
</p>

<h1 align="center">Nortex Assist</h1>

<p align="center">
  A hotkey AI assistant for Windows: ask about selected text, a screenshot<br>
  or anything you type, and control the computer by voice.
</p>

<p align="center">
  <a href="https://github.com/nortex-labs/nortex-assist/releases/latest"><img src="https://img.shields.io/github/v/release/nortex-labs/nortex-assist" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/nortex-labs/nortex-assist" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6" alt="Windows 10 and 11">
</p>

<p align="center">
  <a href="README.md">Русский</a> · <b>English</b>
</p>

> The interface is in English or Russian. On first launch it follows the Windows language; switch it under Settings → Program → Language.

<p align="center">
  <img src="docs/images/screenshot-main-en.png" width="380" alt="Main window">
  &nbsp;
  <img src="docs/images/screenshot-answer-en.png" width="380" alt="A question and its answer">
</p>

## Download

Get it from [Releases](https://github.com/nortex-labs/nortex-assist/releases):

- **`NortexAssist-Setup-X.Y.Z.exe`**: the installer (recommended). No admin rights needed.
- **`nortex-assist.exe`**: the portable version. Just run it. It has no speech recognition on the computer; the rest is the same.

Both update themselves. If Windows SmartScreen warns about an unknown publisher, click "More info" → "Run anyway".

## Quick start

1. Install the app from [Releases](https://github.com/nortex-labs/nortex-assist/releases).
2. Get a free API key, one of:
   - **Groq** (very fast): open [Groq Console](https://console.groq.com/keys), sign up, click "Create API Key" and copy it.
   - **Gemini** (smart, sees pictures): open [Google AI Studio](https://aistudio.google.com/app/apikey), sign in, click "Create API key" and copy it.
3. On first launch the app asks who will answer: pick the AI service and paste the key. Then pick a mascot and, if you like, switch on voice commands.
4. Select some text in any app and press **Alt+W**. The answer appears in a small window; drag it where you like.

## Features

- **One key for everything.** Alt+W works out what to ask: the selected text, or, if nothing is selected, the screen dims slightly: circle what you need, type a question or just choose Ask, Translate or Copy text. A click without a selection takes the whole screen.
- **Text from a picture.** Copy text recognizes the text in the circled area right on your computer, without the internet.
- **Whole window.** The Whole window button asks about the entire window, even the part off the screen (a long page, a document). An empty Enter gives a short summary.
- **Voice.** Hold F8, say your question, let go. With the window open the text goes into the input field; with it closed it is asked right away.
- **Voice helper (optional).** Hold the right Shift and say what to do: open a site, turn the sound down, find the weather. Off at first; understands Russian best.
- **A talk in messages.** The main thing is on top, the details under a line. Below it are suggestions of what to ask next. Point at an answer to translate, copy or rate it; thumbs down gives another one at once.
- **The AI and the mode in the header.** Click the name of the AI: the modes are there too, with For tests showing only a short answer over everything.
- **A mascot.** A spider, a wisp, a hedgehog, a robot, a bat, an owlet or a cat. It sits in the chat window and explains the settings.
- **No dead end at the limit.** If the chosen AI does not answer, the same question goes to another connected one.
- **Pictures in the answer.** Ask what an animal, a place or a thing looks like: the app finds pictures in Wikipedia and Openverse.
- **Looks things up.** The magnifier in the input field gives an answer checked on the web, with links to the sources.
- **Conversation and history.** Ask a follow-up question. The history is encrypted and has a search.
- **Files and pictures.** The + button attaches text files, Show screen adds a screenshot, Ctrl+V pastes a picture. Up to 4 screenshots per question (3 with Groq).
- **Over windows.** Only the words of a short answer, no background or frame; never takes focus, the mouse goes through.
- **Your way.** Theme as in Windows, light or dark, colour, opacity, text size, your own prompt and hotkeys.

## Hotkeys

Change them in the settings: "Keys and screenshots".

| Keys | Action |
|------|--------|
| **Alt+W** | Text selected: ask about it. Nothing selected: circle an area of the screen (a click takes the whole screen) |
| **Alt+Shift+W** | The same, but you can add a note before sending: what exactly to ask |
| **Alt+E** | Open or hide the chat. A recent conversation (up to 15 minutes) goes on |
| **F8** (hold) | Voice: speak while you hold the key |
| **Alt+S** | Repeat the last request, for example after a network error |
| **Right Shift** (hold) | A voice command, if the helper is on |

<p align="center">
  <img src="docs/images/screenshot-snip-en.png" width="760" alt="Alt+W with nothing selected: a circled test question and the panel with Ask, Translate and Copy text">
</p>

**Separate keys.** If you prefer the old way, choose "Separate" under "Keys and screenshots": Alt+Q asks about the selected text, Alt+W takes a screenshot, Alt+E opens the chat, Alt+S repeats, F8 is voice. Users who updated from 1.3 stay in this mode until they switch.

In the window: **Esc** closes one thing at a time: the recording, the answer over windows, the settings, the window, **Enter** sends, **Shift+Enter** starts a new line, **Ctrl+V** pastes a picture, the **microphone** button records (click, speak, click again), the **pin** keeps the window open.

<p align="center">
  <img src="docs/images/screenshot-settings-en.png" width="600" alt="Settings: sections on the left, hints from the mascot">
</p>

## Voice

- Hold **F8** in any app, speak and let go. The icon by the clock changes while you speak.
- If text was selected when you pressed the key, what you say becomes a note to it ("translate", "explain simpler").
- **Esc** cancels. A press shorter than 0.3 s is ignored; a recording lasts at most 60 s.
- A recording without speech (silence, key clicks) is not sent anywhere.
- Speech is recognised by Whisper on Groq if you have a Groq key, otherwise by Gemini.

## Voice helper

Off at first. Switch it on in the settings: "Voice and helper" → "Voice helper". It understands Russian best: the ready commands are Russian, other languages go through the AI.

- **Hold the right Shift**, speak and let go. Or tap it: the helper listens until you tap again.
- It opens programs and sites, closes tabs, plays and pauses music, finds similar songs, changes the volume, sets timers and reminders, presses buttons, tells what is on the screen and points at the place you ask about.
- What it remembers about you is listed in the settings and can be deleted there.
- Before closing a program, shutting down the computer or giving a task to Claude Code it asks "yes or no".
- The icon by the clock tells what it does: the logo with a dot — listening, a coloured circle — hearing or working, green — done.
- It does not listen while a full-screen game is running.

**Speech recognition on this PC.** Optional: the Download button in the same section, about 240 MB. Speech is recognised on your computer: faster, without the internet or limits. Without it, Groq or Gemini recognises speech with your key.

## Uninstalling

Use "Settings → Apps" in Windows for the installed version, or the app's settings: "Program" → "Uninstall": it asks for confirmation and the "Delete" button turns on after 5 seconds. The hidden shortcut **Alt+Shift+Delete** removes the app together with its settings, keys and history at once, without asking.

## Privacy

- API keys, settings and history stay **on your computer only**, in `%APPDATA%\NortexAssist`.
- The files are encrypted with AES-256-GCM. The encryption key is protected by Windows DPAPI.
- Questions, text, screenshots and files are sent **only to the AI service you chose**: Google Gemini, Groq, your own by key, or ChatGPT, Gemini 4 and Claude with your account through Codex, Antigravity CLI and Claude Code installed on your computer. With «Spare AI» on, if the chosen one does not answer, that question goes to the next connected one. If Gemini cannot search the web with your key and you have a Groq key, a question that needs the web goes to Groq.
- **Pictures in the answer** come from Wikipedia and Openverse: only the name of the thing is sent there, not your question.
- **Voice** is recorded in memory only and never saved to disk. It is sent for recognition to Groq (Whisper) if you have a Groq key, otherwise to Gemini. With speech recognition on this PC, voice commands are recognised locally and the recording goes nowhere. The log keeps only service numbers (loudness, recognition confidence), no sound and no text.
- **The voice helper** uses the microphone only while you hold its key or after you switch listening on. Simple commands are done on the computer. Others go to an AI (Groq, Claude Code or the chosen one) with what the command needs: the title and buttons of the window, sometimes a screenshot, and what you asked it to remember. Switched off, it does not listen or watch the keys.
- The app checks GitHub for updates. You can turn this off under "Program" → "Updates".
- Screenshots are never saved to disk. The history keeps only questions and answers.

## License

[MIT](LICENSE) © 2026 Nortex Labs
