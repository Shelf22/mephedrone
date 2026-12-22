# [MEPHEDRONE] for Discord Phoenix

A Sunbird plugin in Rust: encrypted messages, tracking-free links and warnings about bad ones.
Type `/encrypt` in a chat to set a passphrase. Messages work both ways with the [MEPHEDRONE] desktop app and the web reader.

`./test.sh` builds it and runs its tests in Sunbird's stand-in for Discord. **It has never run in the real Phoenix.**

What Sunbird decides, and what that means here:

- If a plugin crashes or takes over 100 ms, Sunbird sends the message as it was typed. The plugin checks every message
  twice and blocks what it can't encrypt, but if the plugin itself is off or has crashed, messages go out readable.
- A plugin can't see the contents of files, so photos aren't cleaned. In encrypted chats files and polls are blocked.
- Decrypted messages are handed to Discord to draw, so Discord's own cache on your disk holds them readable.
- The key is stored in Sunbird's plugin storage. There is no lock screen.
- It asks for the `http` permission only because Sunbird refuses decrypted messages with links in them otherwise.
  It makes no requests of its own.
