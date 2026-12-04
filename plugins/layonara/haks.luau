-- The module's hak list brought to live's: a builder's module.ifo was copied once (New Layonara Module…),
-- so a hak live renames or drops stays listed and the module can't be tested. Only l64_ haks are Layonara's.
local mg = require("@moonglow")
local api = require("api")

local haks = {}

local function ours(name: string): boolean
  return string.sub(string.lower(name), 1, 4) == "l64_"
end

-- The module's hak names, in its order.
function haks.mine(ctx): { string }
  local out = {}
  for _, h in ctx.module:gff("module.ifo").Mod_HakList or {} do
    table.insert(out, tostring(h.Mod_Hak or ""))
  end
  return out
end

-- The module's list with live's l64_ haks: those live dropped removed, those it lacks added after the l64_ hak live has
-- before them (the first before the module's first l64_ hak), the kept ones in live's order in their own places, every
-- other hak where it is. Returns the new list, what was added and removed, and whether the kept ones were reordered.
function haks.plan(mine: { string }, live: { string })
  local wanted, in_live = {}, {}
  for _, n in live do
    local l = string.lower(n)
    if ours(l) and not in_live[l] then
      in_live[l] = true
      table.insert(wanted, l)
    end
  end
  local out, slots, present, removed = {}, {}, {}, {}
  for _, n in mine do
    local l = string.lower(n)
    if not ours(l) then
      table.insert(out, n)
    elseif in_live[l] and not present[l] then
      present[l] = n
      table.insert(out, false)
      table.insert(slots, { at = #out, was = l })
    else
      table.insert(removed, n)
    end
  end
  local reordered, s = false, 0
  for _, w in wanted do
    if present[w] then
      s += 1
      reordered = reordered or slots[s].was ~= w
      out[slots[s].at] = present[w]
    end
  end
  local added = {}
  for i, w in wanted do
    if not present[w] then
      local at = nil
      if i > 1 then
        local before = string.lower(wanted[i - 1])
        for j, n in out do
          if string.lower(n) == before then
            at = j + 1
          end
        end
      end
      if not at then
        for j, n in out do
          if ours(n) then
            at = j
            break
          end
        end
      end
      table.insert(out, at or #out + 1, w)
      present[w] = w
      table.insert(added, w)
    end
  end
  return out, added, removed, reordered
end

-- Live's hak list: { commit, haks }, or nil and why not (refused, not deployed, unreachable).
function haks.live(ctx)
  local ok, r, data = pcall(api.call, ctx, "GET", "/module-haks")
  if not ok then
    return nil, api.said(r)
  end
  if r.status == 404 then
    return nil, "Layonara's builder service can't give live's hak list yet"
  end
  if not r.ok or type(data) ~= "table" or type(data.haks) ~= "table" then
    local said = select(2, pcall(api.fail, ctx, r, data, "Live's hak list"))
    return nil, api.said(said)
  end
  return data
end

local function lines(added, removed, reordered): { string }
  local out = {}
  if #removed > 0 then
    table.insert(out, `Remove (live no longer has them): {table.concat(removed, ", ")}`)
  end
  if #added > 0 then
    table.insert(out, `Add (live's, the module lacks them): {table.concat(added, ", ")}`)
  end
  if reordered then
    table.insert(out, "Put the l64_ haks in live's order")
  end
  return out
end

local function write(ctx, list: { string })
  local value = {}
  for _, n in list do
    table.insert(value, { __struct_id = 8, Mod_Hak = mg.string(n) })
  end
  if ctx.module:gff("module.ifo").Mod_HakList then
    ctx.edit:remove("module.ifo", "Mod_HakList")
  end
  ctx.edit:set("module.ifo", "Mod_HakList", { type = "list", value = value })
end

-- Brings the list to live's if the builder agrees: "same", "changed" or "declined". `ask` is the question's first line.
local function offer(ctx, live, ask: string): string
  local list, added, removed, reordered = haks.plan(haks.mine(ctx), live.haks)
  if #added == 0 and #removed == 0 and not reordered then
    return "same"
  end
  local said = lines(added, removed, reordered)
  for _, l in said do
    ctx.log:info(`Hak list: {l}`)
  end
  if not ctx.ui:confirm(`{ask}\n\n{table.concat(said, "\n")}\n\nYour own haks stay where they are. Change the module's hak list?`) then
    ctx.log:info("The hak list was left as it is")
    return "declined"
  end
  write(ctx, list)
  ctx.log:info(`The module's hak list is live's now ({#added} added, {#removed} removed)`)
  return "changed"
end

-- Update Hak List…
function haks.command(ctx)
  api.signed_in(ctx)
  local live, why = haks.live(ctx)
  if not live then
    api.stop(`The hak list was left as it is: {why}`)
  end
  local got = offer(ctx, live, "The module's hak list differs from live's:")
  if got == "same" then
    ctx.log:info("The module's hak list has live's Layonara haks already")
    ctx.ui:message("The module's hak list has live's Layonara haks already.")
  end
  return if got == "changed" then { label = "Update Hak List" } else nil
end

-- Before Fetch Area and Try on Dev: offers the update once for each change of live's list (a no is kept for that
-- commit). Never stops the command.
function haks.check(ctx)
  local live, why = haks.live(ctx)
  if not live then
    ctx.log:info(`The hak list wasn't compared with live's: {why}`)
    return
  end
  local commit = tostring(live.commit or "")
  if commit ~= "" and ctx.settings.haks_skipped == commit then
    return
  end
  local got = offer(ctx, live, "Live's hak list changed since your module was made, and testing it would miss haks:")
  if got == "declined" and commit ~= "" then
    -- (A module kept in one file has no project to keep it in: asked again next time.)
    pcall(ctx.settings.set, ctx.settings, "haks_skipped", commit)
    ctx.log:info("Plugins › Layonara › Update Hak List… does it later")
  end
end

return haks
