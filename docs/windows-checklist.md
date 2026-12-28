# Murmur on Windows: a 15-minute check

For someone with a Windows 10 or 11 PC and no technical background. Nothing here changes your files.
Have Notepad open. Steps 7 to 10 need Claude Code or Codex signed in (Murmur › AI shows a green tick; if Claude Code asks for Git for Windows, install that first).
If a step doesn't look like the "You should see" line, write down the step number and what you saw, and take a photo or screenshot.

1. **Install and open.** Run `Murmur_…_x64-setup.exe`, then open Murmur from the Start menu.
   *You should see:* the Murmur window, and a small Murmur icon at the bottom right (click the ^ arrow if it is hidden). No black window flashes.
2. **Setup page.** In the Murmur window, open *Setup*.
   *You should see:* microphone and speech both ticked. If the microphone is not, click its button and switch on *Let desktop apps access your microphone*.
3. **Dictate.** Click inside Notepad. Hold **Ctrl + Shift + Space**, say "Can we meet on Thursday at three", let go.
   *You should see:* a pill at the bottom centre of the screen with moving waves, then your sentence typed in Notepad. The pill goes away on its own.
4. **No stuck keys.** Straight after step 3, type `hello` in Notepad.
   *You should see:* `hello` in lower case, and the Start menu did not open.
5. **Your clipboard comes back.** In the Murmur window open *Shortcut* and turn on *Restore my old clipboard* (it is off by default). In Notepad type `ABC`, select it, press Ctrl+C. Dictate a sentence as in step 3. Wait 3 seconds, click an empty line, press Ctrl+V.
   *You should see:* `ABC`, not the sentence. (With the setting off, the sentence is what you should get.)
6. **Administrator apps.** Search the Start menu for Notepad, right-click it, choose *Run as administrator*, click inside it, dictate a sentence.
   *You should see:* nothing typed, the pill saying the app runs as administrator and the text is on your clipboard. Press Ctrl+V: the sentence appears. Close that Notepad.
7. **Prompt Mode.** Right-click the tray icon and tick *Prompt Mode: turn speech into AI prompts*. Click in Notepad, hold the shortcut and say "My app shows an error when I upgrade to the latest version of the library and I am not sure which version to pick". Let go.
   *You should see:* a prompt (a clear, structured request) typed in Notepad, not your own words.
8. **Research, then Skip.** Tap the shortcut once (don't hold it), say the same sentence, click **Research** on the pill, then tap the shortcut again. When the pill says *Researching*, click **Skip**.
   *You should see:* the prompt typed within a second or two, with no findings under it.
9. **Research to the end.** Repeat step 8 without clicking Skip. It can take up to a minute.
   *You should see:* the prompt, then up to six lines under it, each ending in a web address. No black window flashes at any point.
10. **Nothing left running.** Wait 30 seconds. Press Ctrl+Shift+Esc, open the *Details* tab, look for `claude.exe`, `codex.exe` and `node.exe`.
    *You should see:* none that started a minute ago while you were not using Murmur.
11. **Two screens (skip if you have one).** Move the mouse to the other screen, click in a window there, dictate.
    *You should see:* the pill centred above that screen's taskbar, whole and not cut off, even if the screens have different sizes of text (Settings › Display › Scale).
12. **Quit.** Right-click the tray icon, choose *Quit Murmur*.
    *You should see:* the icon disappears, and no Murmur in the *Details* tab.
