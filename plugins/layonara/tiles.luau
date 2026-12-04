-- Try on Dev's tiles: an area on the builder's own tileset (its tile hak in the hak folder, in no live hak) has its tile
-- files sent to dev first, those dev lacks (the service's /tiles/plan, /tiles/blobs and /tiles/commit).
local api = require("api")
local forge = require("forge")

local tiles = {}

tiles.SKIES = "ls_skies"
local FIRST_SKY = 32 -- the Landscaper's skies take skyboxes.2da's rows from here up

local function mb(n): string
  return string.format("%.1f MB", (tonumber(n) or 0) / 1048576)
end

-- The chosen areas' tilesets, each once, in order: { name, skies }.
local function tilesets(ctx, chosen)
  local out, by = {}, {}
  for _, c in chosen do
    if c.kind == "area" and ctx.module:has(c.key .. ".are") then
      local are = ctx.module:gff(c.key .. ".are")
      local name = string.lower(tostring(are.Tileset or ""))
      if #name <= 16 and string.match(name, "^[a-z0-9_]+$") then
        local t = by[name]
        if not t then
          t = { name = name, skies = false }
          by[name] = t
          table.insert(out, t)
        end
        t.skies = t.skies or (tonumber(are.SkyBox) or 0) >= FIRST_SKY
      end
    end
  end
  return out
end

-- Sends the tile files of each chosen area's tileset whose hak is in the hak folder; dev's answer says what it lacks.
function tiles.send(ctx, chosen)
  local reconnect = {}
  for _, t in tilesets(ctx, chosen) do
    if ctx.hak:has(t.name) then
      local haks = { files = t.name }
      if ctx.hak:has(forge.LIBRARY) then
        haks.library = forge.LIBRARY
      end
      if t.skies and ctx.hak:has(tiles.SKIES) then
        haks.skies = tiles.SKIES
      end
      local ok, got = pcall(ctx.hak.upload, ctx.hak, {
        name = t.name,
        haks = haks,
        plan = api.BASE .. "/tiles/plan",
        blobs = api.BASE .. "/tiles/blobs",
        commit = api.BASE .. "/tiles/commit",
        signin = api.SIGNIN,
      })
      if not ok then
        api.upload_failed(t.name, got)
      end
      for _, w in got.warnings or {} do
        ctx.log:info(`{t.name}: {w}`)
      end
      if got.present then
        ctx.log:info(`{t.name}: dev has these tiles already`)
      else
        ctx.log:info(`{t.name}: {got.uploaded} tile files sent ({mb(got.bytes)}), {got.skipped} dev had already`)
        if type(got.commit) == "table" and got.commit.reconnect then
          table.insert(reconnect, t.name)
        end
      end
    end
  end
  if #reconnect > 0 then
    local text = `Dev's files changed (the {table.concat(reconnect, ", ")} tiles). If you are on dev, you'll be disconnected: reconnect from the main menu to get them.`
    ctx.log:warn(text)
    ctx.ui:message(text)
  end
end

-- A refused trial of an area whose tileset dev lacks, its tile hak not in the hak folder: an error saying what puts it there.
function tiles.not_on_dev(ctx, r, data)
  if r.status ~= 400 or type(data) ~= "table" then
    return
  end
  for _, i in data.items or {} do
    for _, p in i.problems or {} do
      local name = string.match(tostring(p), "no tileset ([%w_]+)")
      if name and i.key and not ctx.hak:has(name) then
        api.log_problems(ctx, data)
        local from = forge.source(ctx, i.key)
        local how = if from and from.name == name
          then "bring it with Plugins › Layonara › From the Forge… (or press Try on dev in the Forge)"
          else "export the area from the Landscaper (it writes the hak there), or bring your Forge export with Plugins › Layonara › From the Forge…"
        api.stop(`{i.key}: its {name} tiles aren't on dev, and its tile hak {name}.hak isn't in your hak folder: {how}, then Try on Dev again`)
      end
    end
  end
end

return tiles
