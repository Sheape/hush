# Android measurements

These results came from the GPUI port and hush on an Android 15 arm64 emulator on 2026-12-25, with a 1080 × 2400 display at density 2.625. The daemon ran simulated agents. Repeat the checks on hardware before drawing conclusions about battery life or scrolling.

## Window and input

- Reopening an activity in a surviving process could create a second GPUI app and crash. Moving the task to the background on Back avoided it. Font, locale and layout changes also need to stay in the current activity.
- At target SDK 35 the port supplied no IME inset. The keyboard covered the composer. The sideload build targets 34 until that path is fixed.
- Back can dismiss the keyboard and deliver Escape. Consume the dismissal first and release field focus so the next tap can reopen the keyboard.
- Query the window appearance on open. The application and window initially disagreed. Rotation, theme changes and larger text worked. System text size changes applied on restart.
- The port could not draw the system emoji format. The bundled bitmap Noto Color Emoji worked. Arabic and Hindi needed explicit mappings for the fonts shipped on that image.
- An early prototype stopped accepting input on one initial launch. Ten more starts did not reproduce it. The cause is unknown.

## Connections and approvals

- Pairing by link filled in a form and waited for confirmation. Removing the machine revoked the device, deleted its local token and stopped the service. Android Keystore protects the stored token.
- The service must know which machines to watch before returning from startup. An empty list while credentials loaded used to stop it before Android allowed a restart.
- A request was announced in forced Doze with the screen off and no battery exemption, including a trial three minutes into Doze. The service used a 60-second heartbeat. A killed service restarted in 1–4 seconds.
- An approval worked after process death. Answering elsewhere withdrew the notification. A locked device required unlock. At 411 dp, about 278 dp remained for the text. Long commands must open in the app for review.

## Limits of the measurements

The build measured 28.5 MB including a 10 MB emoji font. PSS was 75 MB with the window and 19 MB with the service alone. A frame consumed 93–122 ms of CPU in the emulator, mostly in its graphics stack and kernel. Physical-device timing, long Doze, Tailscale, Gboard and TalkBack were untested.
