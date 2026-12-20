# The Layonara plugin

Moonglow's Layonara build comes with this plugin, installed and enabled
at its first start. Its commands are in **Plugins › Layonara**, and
those for an area also in an area's right-click menu (Send for Review
also in a blueprint's). **New Layonara
Module…** is also in **File**, after Open Folder…, and on the Welcome
page, with no module open.

| Command | What it does |
| --- | --- |
| **Sign In…** | Signs you in with your Layonara account (auth.layonara.com): Moonglow shows a code to enter there. Once per computer. |
| **New Layonara Module…** | Downloads Layonara's module for builders (nwn-module's nasher target `bare`: its blueprints, palettes and bare areas, `module.ifo`, `nasher.cfg` and `moonglow.toml`, which names the NWSync server) into a folder you choose, and opens it as target `bare`. A folder with files in it is asked about first. Areas then come with Fetch Area…. |
| **Fetch Area…** | Brings an area from Layonara's database into the open module (by its resref, tag or part of its name). An area you have already is merged with live's changes since your copy; where both changed the same thing, you choose. |
| **Fetch Blueprint…** | Brings one live blueprint (a creature, item, placeable, door, encounter, store, sound, trigger or waypoint) from Layonara's database into the open module, by its kind and resref (`cr_bandit`, or `cr_bandit.utc`), so a blueprint added or changed in the website's Game editor since you made your module can be painted or used in encounters. A selected blueprint is the default. If the module has a copy that differs, it asks before replacing it. |
| **Update Blueprints…** | Brings the open module's blueprints (all nine kinds) up to date with live in one go. It compares each live blueprint with your copy and shows the differences, grouped by kind: **new on live** and **changed on live** are ticked; those **changed by you**, **changed by you and on live since**, or that **differ from live's with no record of where your copy came from** are not, since taking live's loses your work. It fetches what you tick (500 blueprints to one of your 200 fetches a day; the whole module is about 20) and records each, says in the log which couldn't be fetched, and Undo takes it all back. Blueprints live has retired are left as they are. |
| **From the Forge…** | Lists your own exports in the Forge (the area each becomes, when exported, the tile hak's size, and whether it was sent for review or its tiles published), and brings the one you pick into the open module: its area files, the new blueprints it uses, its tile hak and your Forge texture library (`ls_textures.hak`) into your hak folder (skipped where yours is the Forge's already), listed in the module's haks. Moonglow shows those haks over the server's NWSync content. If the module has the area already, it asks first and names what you would lose, then replaces the whole area. |
| **Update Hak List…** | Brings the module's Layonara haks (those named `l64_…`) to live's hak list: a hak live dropped or renamed is taken off, one live added is put in at live's place among them, and they follow live's order. Your own haks (a tile hak, `ls_textures`, `ls_skies`, any other) stay where they are. It lists the changes and asks first; Undo takes them back. |
| **Try on Dev** | Puts the selected (or open) areas on the dev server, unsaved edits included, then says how to get there (`;forge`). An area on your own tileset (its tile hak, `<tileset>.hak`, in your hak folder) has its tile files sent first, only those dev lacks (with your Forge texture library `ls_textures.hak`, and the Landscaper skies `ls_skies.hak` for a Landscaper sky, where they are in the hak folder); if dev's files changed, it says to reconnect from the main menu. If live's copy changed since yours, it asks: update first (the merge), try anyway on dev, or cancel. |
| **Send for Review…** | Sends the selected (or open) areas, or blueprints (items, creatures, placeables, doors, stores, encounters, sounds, triggers and waypoints, from the module tree or a palette), to the staff's review queue with a note of what you changed. The blueprints of one send become one blueprint draft on the website (Atlas › Blueprint drafts); a new blueprint is listed in its palette category there. |
| **Trial Status** | What of yours is on the dev server, and when the trial ends (1 hour without activity, 4 in all). |
| **Release…** | Puts your trial areas on dev back to live's. |
| **Sign Out** | Signs you out on this computer. |

The revision each area of your module came from is kept in the module
itself, as the local `LAYO_EXPORT_REVS` of `module.ifo` (as the
website's builder modules have it), and recorded again after each fetch
and merge. A blueprint's is kept there too, as `uti:<resref>`, recorded by **Fetch Blueprint…** and **Update Blueprints…**, with what
was fetched in the local `LAYO_BP_SEEN`: part of live's content hash and a hash of the copy written, so the next update
tells live's changes from yours. A copy with no record (every blueprint of a module made before Update Blueprints)
is compared with live's by content, once, when you agree: one the same is recorded as live's; one that differs is
yours if its recorded revision is live's, and otherwise unknown (it may be your work or an older live copy), and
either is left unticked. A
blueprint has no merge yet: if live's is newer than your copy, or no
revision is recorded for it (the module from **New Layonara Module…**
has none), Send for Review asks, and sends it as a change to live's
revision; the reviewer sees every difference from live, so a change
someone published since is not lost unseen. An area from the Forge also has its Forge export kept, in
the local `LAYO_FORGE` (`{area: {name, export}}`): **Send for Review**
sends it, so the review pairs your area with the Forge's Publish of its
tiles (either order). If you exported it again in the Forge since, the
review is refused: fetch it again.

**Try on Dev** reads each area's tileset: where its tile hak is in your
hak folder (the Landscaper exports it there; **From the Forge…** brings
a Forge export's), Moonglow sends its tile files to dev before the area,
in batches, only those dev doesn't have already (a tileset the live haks
have sends nothing); the status bar shows the progress, Cancel stops it,
and the next Try on Dev goes on from where one stopped. An area whose
tile hak isn't in your hak folder goes alone, as before: if dev has no
tiles for it, the refusal says to export it from the Landscaper or bring
it with **From the Forge…** (or, for a Forge area, to press **Try on
dev** in the Forge).

Your module's `module.ifo` was copied once, so when live drops or
renames a hak your module still names the old one, and testing it says
the hak is missing. **Fetch Area…** and **Try on Dev** compare the hak
list with live's first and, where it differs, offer **Update Hak
List…**'s change. A no is kept for that version of live's list (the
setting *Hak list update declined for*): they ask again when live's
changes. If the list can't be had (the service doesn't offer it yet, or
can't be reached), they carry on and say so in the log.

It talks to `builders.layonara.com` only (Moonglow asks you before its
first request) and to `auth.layonara.com` to sign in. Publishing stays
on the website.

The service's routes: `docs/builder-api.md` in layonara-ops-api. The
tests (`mg plugin test plugins/layonara`) run against a stub of it.
