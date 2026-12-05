# Picked Brandfetch logos are the user's own downloads

Decided 2026-12-05. Replaces the Brandfetch refresh design in [#127](https://github.com/Duresa7/OpenTouchDeck/issues/127) and the design answer in [docs/research/icon-sources.md](../research/icon-sources.md).

Brandfetch access is bring-your-own-key. Open TouchDeck ships no client ID or API key. A person searches Brandfetch and picks a logo. Open TouchDeck downloads it with the person's key and saves it for that person's own use. The operator decided that the picked logo is that person's own downloaded icon, as if they had downloaded it themselves, so their own Brandfetch terms apply.

The earlier design fetched every picked logo again from day 25 and deleted its cached original at 30 days. It is dropped. It made Open TouchDeck enforce one reading of Brandfetch's terms on the person's behalf, and on the free plan it could spend the person's limited Brand API requests without them asking. Picked logos never expire, on the PC or on Devices.

## Consequences

- The Companion does no automatic Brandfetch refresh and deletes no picked logo because of its age.
- The Brandfetch logos page has a **Refresh logos** button. It gets each picked logo again with the person's API key. When a logo changed, Tiles that use it offer the new version in the Layout editor; nothing is pushed to a Device on its own.
- The Brandfetch logos page and the icon picker's Brandfetch section say: "Logos come from Brandfetch through your own API key, so your Brandfetch terms apply." The page also says: "Logos you pick are saved on this PC and on your Devices, like files you download yourself. They don't expire."
- People whose Brandfetch plan or agreement has stricter storage rules manage those rules under their own agreement. Open TouchDeck does not turn them into automatic deletion.
