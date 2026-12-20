-- Fetch Blueprint…: one live blueprint into the module, its revision recorded for Send for Review.
local api = require("api")
local res = require("res")

local blueprint = {}

-- The kinds in the form's order, with their names.
local KINDS = {
  { ext = "utc", name = "Creature", names = "Creatures" }, { ext = "uti", name = "Item", names = "Items" },
  { ext = "utp", name = "Placeable", names = "Placeables" }, { ext = "utd", name = "Door", names = "Doors" },
  { ext = "ute", name = "Encounter", names = "Encounters" }, { ext = "utm", name = "Store", names = "Stores" },
  { ext = "uts", name = "Sound", names = "Sounds" }, { ext = "utt", name = "Trigger", names = "Triggers" },
  { ext = "utw", name = "Waypoint", names = "Waypoints" },
}
blueprint.KINDS = KINDS

-- Records a live blueprint the module's copy now is (as a fetch answered it), for Send for Review and Update Blueprints.
function blueprint.keep(ctx, book, ext: string, key: string, live)
  res.keep(book, ext, key, tonumber(live.rev) or 0, tostring(live.sha or ""), res.hash_of(ctx, ext, key))
end

-- Writes a live blueprint (as a fetch answered it) into the module and records it.
function blueprint.take(ctx, book, ext: string, key: string, live)
  res.write(ctx, ext, key, live.docs)
  blueprint.keep(ctx, book, ext, key, live)
end

local function choice(k): string
  return `{k.name} ({k.ext})`
end

-- The resref and kind asked for: "cr_bandit", or "cr_bandit.utc" (its extension over the kind chosen).
local function parse(text: string, ext: string): (string, string)
  local key = string.lower((string.gsub(text, "^%s*(.-)%s*$", "%1")))
  local base, got = string.match(key, "^(.+)%.(%w+)$")
  if base then
    if not res.is_blueprint(got) then
      api.stop(`{key}: Fetch Blueprint takes utc, uti, utp, utd, ute, utm, uts, utt and utw`)
    end
    key, ext = base, got
  end
  if not string.match(key, "^[a-z0-9_]+$") or #key > 16 then
    api.stop(`{key} is no resref: lower case letters, digits and _, at most 16`)
  end
  return key, ext
end

function blueprint.fetch(ctx)
  api.signed_in(ctx)
  local chosen = res.chosen(ctx, true)
  local at = chosen[1]
  local default = KINDS[1]
  for _, k in KINDS do
    if at and k.ext == at.kind then
      default = k
    end
  end
  local choices, by = {}, {}
  for _, k in KINDS do
    table.insert(choices, choice(k))
    by[choice(k)] = k.ext
  end
  local a = ctx.ui:form({
    title = "Fetch a blueprint from Layonara",
    fields = {
      { id = "kind", label = "Kind", type = "choice", choices = choices, default = choice(default) },
      { id = "resref", label = "Resref (as the Game editor shows it)", default = if at and at.kind ~= "area" then at.key else "" },
    },
  })
  if not a or (a.resref or "") == "" then
    return
  end
  local key, ext = parse(a.resref, by[a.kind] or default.ext)
  local file = `{key}.{ext}`
  local r, live = api.call(ctx, "GET", `/res/{ext}/{key}`)
  if not r.ok then
    -- (A bare "Not Found" is the service itself closed, which api.fail says.)
    if r.status == 404 and api.detail(r, live) ~= "Not Found" then
      api.stop(`{file} is not live on Layonara: it was never published, or it was retired. Check its kind and resref in the Game editor.`)
    end
    api.fail(ctx, r, live, file)
  end
  if type(live) ~= "table" or type(live.docs) ~= "table" or live.docs[ext] == nil then
    api.stop(`{file}: Layonara's builder service answered no blueprint`)
  end
  local rev = tonumber(live.rev) or 0
  local book = res.book(ctx)
  local base = res.seen(book, ext, key)
  if res.has(ctx, ext, key) then
    if res.same(ctx, ext, key, live.docs) then
      blueprint.keep(ctx, book, ext, key, live)
      local changed = book.changed
      res.save(ctx, book)
      ctx.log:info(`{file}: your copy is live's revision {rev} already`)
      return if changed then { label = `Fetch Blueprint {file}` } else nil
    end
    local from = if base == 0
      then "has no record of the revision it came from"
      elseif base == rev then `is from live's revision {rev}, and changed`
      else `is from revision {base}`
    if not ctx.ui:confirm(`Your copy of {file} {from}. Replace it with live's revision {rev}? Your changes to it are lost.`) then
      ctx.log:info(`{file}: kept your copy`)
      return
    end
  end
  local had = res.has(ctx, ext, key)
  blueprint.take(ctx, book, ext, key, live)
  res.save(ctx, book)
  ctx.log:info(`{file}: {if had then "replaced with" else "fetched,"} live's revision {rev}`)
  if type(live.origin) == "string" and string.sub(live.origin, 1, 4) == "hak:" then
    ctx.log:info(`{file}: live's is in the hak {string.sub(live.origin, 5)}; the module's copy now comes before it`)
  end
  return { label = `Fetch Blueprint {file}` }
end

return blueprint
