-- Update Blueprints…: the module's blueprints brought to live's, every kind in one go, never the builder's own edits unasked.
local api = require("api")
local res = require("res")
local blueprint = require("blueprint")

local update = {}

local BATCH = 500 -- items a fetch call takes (POST /res/fetch)
local JOB_REQUESTS = 190 -- of the job's 200 requests, some kept for signing in
local BURST, BURST_SECONDS = 30, 11 -- at most 30 requests in 10 s (os.time counts whole seconds)
local LISTED = 8 -- the builder's own work is listed one by one up to this many a group

-- The categories, in the form's order: whether ticked at first, and whether taking live's loses the builder's work.
local CATS = {
  { id = "new", ticked = true, said = "new on live" },
  { id = "live", ticked = true, said = "changed on live" },
  { id = "mine", ticked = false, yours = true, said = "changed by you (live's is the revision yours came from)" },
  { id = "both", ticked = false, yours = true, said = "changed by you and on live since" },
  { id = "unknown", ticked = false, yours = true, said = "differ from live's, with no record of where your copy came from" },
}

-- Requests within the job's limits: spaced to 30 in 10 s, and counted against its 200.
local function pacer()
  local sent = {}
  local p = {}
  function p.left(): number
    return JOB_REQUESTS - #sent
  end
  function p.call(ctx, method: string, path: string, body: any?)
    if #sent >= BURST then
      local since = sent[#sent - BURST + 1]
      -- (The API has no sleep; this is reached only past 30 calls, and only a call that comes back at once waits.)
      while os.time() - since < BURST_SECONDS do
      end
    end
    table.insert(sent, os.time())
    return api.call(ctx, method, path, body)
  end
  return p
end

local function file(kind: string, key: string): string
  return `{key}.{kind}`
end

-- Fetches blueprints, 500 a call, asking again for a response's `more`: `each(item)` for each one fetched,
-- `gone(m)` for each missing. Returns nil, or why it stopped early (then the rest weren't fetched).
local function fetch(ctx, pace, wanted, each, gone, note: string): string?
  local at, carry, done = 1, {}, 0
  while at <= #wanted or #carry > 0 do
    if pace.left() <= 0 then
      return "Moonglow's 200 requests a job are used: run Update Blueprints again for the rest"
    end
    local batch = carry
    while #batch < BATCH and at <= #wanted do
      table.insert(batch, { kind = wanted[at].kind, key = wanted[at].key })
      at += 1
    end
    ctx.progress(done, #wanted, note)
    local ok, r, data = pcall(pace.call, ctx, "POST", "/res/fetch", { items = batch })
    if not ok then
      return api.said(r)
    end
    if not r.ok or type(data) ~= "table" then
      return api.said(select(2, pcall(api.fail, ctx, r, data, "Fetching blueprints")))
    end
    local items = if type(data.items) == "table" then data.items else {}
    for _, i in items do
      each(i)
      done += 1
    end
    for _, m in (if type(data.missing) == "table" then data.missing else {}) do
      gone(m)
      done += 1
    end
    carry = {}
    for _, m in (if type(data.more) == "table" then data.more else {}) do
      table.insert(carry, { kind = m.kind, key = m.key })
    end
    if #items == 0 and #carry > 0 then
      return "Layonara's builder service gave none of the blueprints asked for"
    end
  end
  ctx.progress(done, #wanted, note)
  return nil
end

-- Live's blueprints of every kind: { kind = { key = item } }.
local function live_lists(ctx, pace)
  local out = {}
  for n, k in blueprint.KINDS do
    ctx.progress(n - 1, #blueprint.KINDS, "Reading live's lists")
    local r, data = pace.call(ctx, "GET", `/res/{k.ext}`)
    if not r.ok or type(data) ~= "table" then
      api.fail(ctx, r, data, `Live's list of {string.lower(k.names)}`)
    end
    local by = {}
    for _, i in (if type(data.items) == "table" then data.items else {}) do
      if type(i.key) == "string" then
        by[string.lower(i.key)] = i
      end
    end
    out[k.ext] = by
  end
  return out
end

-- The module's blueprints of a kind, by key.
local function module_keys(ctx, ext: string)
  local out = {}
  for _, name in ctx.module:resources(ext) do
    local key = string.match(name, "^(.+)%.%w+$")
    if key then
      out[string.lower(key)] = true
    end
  end
  return out
end

-- Each live blueprint compared with the module's copy: the categories' lists ({kind, key, live}), the copies with no
-- record (to compare by content), and the recorded ones live no longer has.
local function compare(ctx, book, live)
  local cats, unrecorded, retired, same = {}, {}, {}, 0
  for _, c in CATS do
    cats[c.id] = {}
  end
  for _, k in blueprint.KINDS do
    local here = module_keys(ctx, k.ext)
    local keys = {}
    for key in live[k.ext] do
      table.insert(keys, key)
    end
    table.sort(keys)
    for _, key in keys do
      local l = live[k.ext][key]
      local item = { kind = k.ext, key = key, live = l }
      local _, seen = res.seen(book, k.ext, key)
      if not here[key] then
        table.insert(cats.new, item)
      elseif not seen then
        table.insert(unrecorded, item)
      else
        local theirs = string.sub(seen, 17)
        local live_changed = string.sub(seen, 1, 16) ~= string.sub(tostring(l.sha or ""), 1, 16)
        if theirs == "?" then
          table.insert(cats.unknown, item)
        else
          local mine = theirs == "*" or theirs ~= res.hash_of(ctx, k.ext, key)
          if mine and live_changed then
            table.insert(cats.both, item)
          elseif mine then
            table.insert(cats.mine, item)
          elseif live_changed then
            table.insert(cats.live, item)
          else
            same += 1
          end
        end
      end
    end
    for key in here do
      local _, seen = res.seen(book, k.ext, key)
      if seen and not live[k.ext][key] then
        table.insert(retired, file(k.ext, key))
      end
    end
  end
  return cats, unrecorded, retired, same
end

-- Copies with no record, compared with live's by content: the same are recorded as live's; one that differs is the
-- builder's where its recorded revision is live's, else unknown (both recorded, so the next run needn't fetch them).
-- Answers how many were the same, the differing ones' docs by file, and why it stopped early (nil: it didn't).
local function by_content(ctx, pace, book, unrecorded, cats): (number, any, string?)
  local by, docs, same = {}, {}, 0
  for _, u in unrecorded do
    by[file(u.kind, u.key)] = u
  end
  local stopped = fetch(ctx, pace, unrecorded, function(i)
    local u = by[file(tostring(i.kind), string.lower(tostring(i.key)))]
    if not u or type(i.docs) ~= "table" then
      return
    end
    local sha, rev = tostring(i.sha or ""), tonumber(i.rev) or 0
    if res.same(ctx, i.kind, u.key, i.docs) then
      res.keep(book, i.kind, u.key, rev, sha, res.hash_of(ctx, i.kind, u.key))
      same += 1
      return
    end
    local base = res.seen(book, i.kind, u.key)
    u.live = i
    docs[file(i.kind, u.key)] = i
    if base == rev then
      res.keep(book, i.kind, u.key, nil, sha, "*")
      table.insert(cats.mine, u)
    else
      res.keep(book, i.kind, u.key, nil, sha, "?")
      table.insert(cats.unknown, u)
    end
  end, function(m)
    ctx.log:warn(`{file(tostring(m.kind), tostring(m.key))}: not compared, {m.detail or m.reason or "the service didn't give it"}`)
  end, "Comparing your copies with live's")
  return same, docs, stopped
end

local function names_of(list, most: number): string
  local keys = {}
  for n, i in list do
    if n > most then
      table.insert(keys, `… {#list - most} more`)
      break
    end
    table.insert(keys, i.key)
  end
  return table.concat(keys, ", ")
end

-- The summary, grouped by kind, as a form of ticks: the chosen items, or nil (closed).
local function choose(ctx, cats, same: number, extra: { string })
  local fields, groups, total = {}, {}, 0
  for _, c in CATS do
    for _, k in blueprint.KINDS do
      local list = {}
      for _, i in cats[c.id] do
        if i.kind == k.ext then
          table.insert(list, i)
        end
      end
      if #list > 0 then
        total += #list
        local warn = if c.yours then ": taking live's loses your work" else ""
        if c.yours and #list <= LISTED then
          for _, i in list do
            local id = `{c.id}:{i.kind}:{i.key}`
            table.insert(fields, { id = id, label = `{file(i.kind, i.key)} {c.said}{warn}`, type = "check", default = false })
            table.insert(groups, { id = id, items = { i } })
          end
        else
          local id = `{c.id}:{k.ext}`
          local label = `{k.names}: {#list} {c.said}{warn} ({names_of(list, 6)})`
          table.insert(fields, { id = id, label = label, type = "check", default = c.ticked })
          table.insert(groups, { id = id, items = list })
        end
      end
    end
  end
  if total == 0 then
    return {}, 0
  end
  local lines = { `{total} of the module's blueprints differ from live's; {same} are live's already.` }
  for _, e in extra do
    table.insert(lines, e)
  end
  table.insert(lines, "Ticked ones are fetched, 500 to one of your 200 fetches a day. Undo takes it all back.")
  local a = ctx.ui:form({ title = table.concat(lines, "\n"), fields = fields })
  if not a then
    ctx.log:info("Update Blueprints: closed, nothing fetched")
    return {}, total
  end
  local chosen = {}
  for _, g in groups do
    if a[g.id] then
      for _, i in g.items do
        table.insert(chosen, i)
      end
    end
  end
  return chosen, total
end

-- Update Blueprints…
function update.command(ctx)
  api.signed_in(ctx)
  local pace = pacer()
  local live = live_lists(ctx, pace)
  local book = res.book(ctx)
  local cats, unrecorded, retired, same = compare(ctx, book, live)
  if #retired > 0 then
    ctx.log:info(`No longer live (retired), kept as they are: {table.concat(retired, ", ")}`)
  end
  local extra, held, stopped = {}, {}, nil
  if #unrecorded > 0 then
    local calls = math.ceil(#unrecorded / BATCH)
    local ask = `{#unrecorded} of the module's blueprints have no record of the live revision they came from (a module made `
      .. `before Update Blueprints, or a blueprint you made with a live one's resref). Compare them with live's by content? `
      .. `It takes about {calls} of your 200 fetches a day, once: they are recorded.`
    if ctx.ui:confirm(ask) then
      local alike
      alike, held, stopped = by_content(ctx, pace, book, unrecorded, cats)
      same += alike
      ctx.log:info(`{alike} of the {#unrecorded} with no record are live's already, recorded so`)
      if stopped then
        ctx.log:warn(`Comparing stopped: {stopped}`)
        table.insert(extra, `Comparing stopped early: {stopped}`)
      end
    else
      ctx.log:info(`{#unrecorded} with no record were not compared`)
      table.insert(extra, `{#unrecorded} with no record were not compared.`)
    end
  end
  for _, c in CATS do
    for _, i in cats[c.id] do
      ctx.log:info(`{file(i.kind, i.key)}: {c.said}`)
    end
  end
  local chosen, total = choose(ctx, cats, same, extra)
  if #chosen == 0 then
    -- (What comparing learned is kept, so the next run needn't fetch it again.)
    local recorded = res.save(ctx, book)
    local text = if total == 0
      then `The module's blueprints are live's already ({same}).`
      else `Nothing fetched: the {total} that differ from live's are left as they are.`
    if #extra > 0 then
      text ..= "\n\n" .. table.concat(extra, "\n")
    end
    ctx.log:info(text)
    ctx.ui:message(text)
    return if recorded then { label = "Update Blueprints (records)" } else nil
  end
  local written, yours, missing = 0, 0, 0
  local yours_of = {}
  for _, c in CATS do
    if c.yours then
      for _, i in cats[c.id] do
        yours_of[file(i.kind, i.key)] = true
      end
    end
  end
  local function take(i, ext: string, key: string)
    blueprint.take(ctx, book, ext, key, i)
    written += 1
    if yours_of[file(ext, key)] then
      yours += 1
      ctx.log:warn(`{file(ext, key)}: replaced with live's revision {i.rev} (your changes to it are gone; Undo brings them back)`)
    else
      ctx.log:info(`{file(ext, key)}: live's revision {i.rev}`)
    end
  end
  -- (Copies compared by content were fetched already: only the rest cost fetches.)
  local wanted = {}
  for _, i in chosen do
    local had = held[file(i.kind, i.key)]
    if had then
      take(had, i.kind, i.key)
    else
      table.insert(wanted, i)
    end
  end
  local by = {}
  for _, i in wanted do
    by[file(i.kind, i.key)] = i
  end
  local why = nil
  if #wanted > 0 then
    why = fetch(ctx, pace, wanted, function(i)
      local w = by[file(tostring(i.kind), string.lower(tostring(i.key)))]
      if w and type(i.docs) == "table" and i.docs[w.kind] ~= nil then
        take(i, w.kind, w.key)
      end
    end, function(m)
      missing += 1
      ctx.log:warn(`{file(tostring(m.kind), tostring(m.key))}: not fetched, {m.detail or m.reason or "the service didn't give it"}`)
    end, "Fetching live's blueprints")
  end
  local recorded = res.save(ctx, book)
  local lines = { `{written} of {#chosen} chosen blueprints are live's now.` }
  if yours > 0 then
    table.insert(lines, `{yours} of them had your changes, now replaced (in the log).`)
  end
  if missing > 0 then
    table.insert(lines, `{missing} couldn't be fetched (in the log).`)
  end
  if why then
    ctx.log:error(why)
    table.insert(lines, `It stopped early: {why}`)
  end
  if #chosen < total then
    table.insert(lines, `{total - #chosen} left as they are.`)
  end
  ctx.log:info(table.concat(lines, " "))
  ctx.ui:message(table.concat(lines, "\n"))
  if written == 0 and not recorded then
    return nil
  end
  return { label = if written > 0 then `Update Blueprints ({written})` else "Update Blueprints (records)" }
end

return update
