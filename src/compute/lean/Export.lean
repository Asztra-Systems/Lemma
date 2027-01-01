module
public import LeanExport.Basic
public import Lean.Setup
public meta import LeanExport.Basic
public meta import Lean.Setup
open Lean

/-- The module of a private name `_private.<module>.0.<name>`. -/
meta def moduleOf? : Name → Option Name
  | .str p _ => moduleOf? p
  | .num p 0 => if p.getRoot == `_private then some (p.replacePrefix `_private .anonymous) else moduleOf? p
  | .num p _ => moduleOf? p
  | .anonymous => none

/-- The same name in memory of its own. -/
meta def copy : Name → Name
  | .str p s => .str (copy p) (String.ofList s.toList)
  | .num p n => .num (copy p) n
  | .anonymous => .anonymous

/-- What the module in this file imports. Nothing of what is returned lies in the region, so somebody can free that. -/
meta unsafe def importsOf (file : System.FilePath) : IO (Array Name × CompactedRegion) := do
  let some (d, region) := (← readModuleDataParts #[file]).back? | throw <| .userError "no data"
  return (d.imports.map fun i => copy i.module, region)

/-- `lean --run Export.lean <setup.json> <list> <constant>` -/
public meta unsafe def main (args : List String) : IO UInt32 := do
  let [setup, list, target] := args | throw <| .userError "a setup, a list and a constant"
  let setup ← ModuleSetup.load setup
  let target := target.toName
  let parts (m : Name) : IO ImportArtifacts :=
    if let some a := setup.importArts.find? m then pure a else throw <| .userError s!"no files for {m}"
  let arts (full : NameSet) : NameMap ImportArtifacts := setup.importArts.foldl (init := {}) fun all m a =>
    all.insert m <| if full.contains m then a else .ofArrays (a.toArrays.modify 0 (·.take 1))
  if ← System.FilePath.pathExists list then
    let full := (← IO.FS.lines list).foldl (init := ({} : NameSet)) fun all line => all.insert line.toName
    let imports := full.toArray.map fun m => { module := m, importAll := true }
    let env ← importModules imports {} (level := .exported) (arts := arts full)
    LeanExport.dumpEnv env (some [target])
    return 0
  -- Everything below it, also what only its proofs need.
  let mut below : NameSet := ({} : NameSet).insert setup.name
  let mut left := [setup.name]
  while !left.isEmpty do
    let m := left.head!
    left := left.tail!
    let some file := (← parts m).toArrays[0]![0]? | throw <| .userError "no file"
    let (names, region) ← importsOf file
    -- Otherwise all of Mathlib would be in memory twice once Lean imports it. What Lean had to copy because it runs with the same
    -- module itself cannot be freed on Windows without ending it. That is only a part of Lean's own library.
    if region.isMemoryMapped then region.free
    for name in names do
      if !below.contains name then
        below := below.insert name
        left := name :: left
  let env ← importModules (below.toArray.map fun m => { module := m }) {} (level := .exported) (arts := arts {})
  let known ← IO.mkRef ({} : NameMap (Std.HashMap Name ConstantInfo))
  let look (m c : Name) : IO (Option ConstantInfo) := do
    let map ← if let some map := (← known.get).find? m then pure map else
      let some (d, _) := (← readModuleDataParts (← parts m).toArrays[0]!).back? | throw <| .userError "no data"
      let mut map : Std.HashMap Name ConstantInfo := {}
      for n in d.constNames, i in d.constants do map := map.insert n i
      known.modify (·.insert m map)
      pure map
    return map[c]?
  let moduleOf (c : Name) : Option Name := (env.getModuleIdxFor? c).map fun i => env.header.moduleNames[i]!
  let rec owner (c : Name) : Option Name := if c.isAnonymous then none else moduleOf c <|> owner c.getPrefix
  let mut need : NameSet := ({} : NameSet).insert setup.name
  let mut seen : NameHashSet := {}
  let mut todo := [(target, setup.name)]
  while !todo.isEmpty do
    let (c, from_) := todo.head!
    todo := todo.tail!
    if seen.contains c then continue
    seen := seen.insert c
    let mut found : Option (Name × ConstantInfo) := none
    if let some i := env.find? c then
      if !(i matches .axiomInfo _) then found := some (.anonymous, i)
    if found.isNone then
      for m? in [moduleOf c, moduleOf? c, some from_, owner c] do
        if let some m := m? then
          if found.isNone then
            if let some i ← look m c then found := some (m, i)
    let some (m, info) := found | throw <| .userError s!"no module has {c}, which {from_} wants"
    if !m.isAnonymous then need := need.insert m
    let here := if m.isAnonymous then from_ else m
    let mut next := info.type.getUsedConstants
    if let some v := info.value? (allowOpaque := true) then next := next ++ v.getUsedConstants
    match info with
    | .inductInfo i => next := next ++ i.ctors ++ i.all
    | .ctorInfo i => next := next.push i.induct
    | .recInfo i => for r in i.rules do next := next.push r.ctor ++ r.rhs.getUsedConstants
    | _ => pure ()
    for n in next do unless seen.contains n do todo := (n, here) :: todo
  -- What a module takes with `import all` has to be there completely as well.
  let mut more := need.toList
  while !more.isEmpty do
    let m := more.head!
    more := more.tail!
    let some (d, _) := (← readModuleDataParts (← parts m).toArrays[0]!).back? | throw <| .userError "no data"
    for x in d.imports do
      if x.importAll && !need.contains x.module then
        need := need.insert x.module
        more := x.module :: more
  IO.FS.writeFile list ("\n".intercalate (need.toList.map (·.toString (escape := false))))
  IO.eprintln s!"{below.size} modules, {seen.size} constants, private parts of {need.size}"
  return 0
