module
public import Lean
public meta import Lean
open Lean Elab Parser

/-- What ordinary definitions are made of. Every other command is refused. -/
meta def commands : List Name := [``Command.declaration, ``Command.mutual, ``Command.in, ``Command.open, ``Command.namespace,
  ``Command.section, ``Command.end, ``Command.variable, ``Command.universe, ``Command.moduleDoc, `lemma]

meta def declarations : List Name := [``Command.definition, ``Command.abbrev, ``Command.theorem, ``Command.instance,
  ``Command.structure, ``Command.inductive, ``Command.classInductive]

meta def modifiers : List Name := [``Command.docComment, ``Term.attributes, ``Command.protected, ``Command.noncomputable, ``Command.nonrec,
  ``Command.private]

meta def attributes : List String := ["simp", "ext", "reducible", "inline"]

/-- These run what the text says while Lean reads it, or something else on this computer. Whoever changes the version of Lean or
Mathlib has to look for them again: they are all that get to `evalExpr`, `evalTerm`, a compiled constant or a file, and all that
Lean replaces with one of them. -/
meta def runs : List Name := [`Lean.byElab, `Lean.includeStr, `Qq.termBy_elabq_, ``Tactic.runTac, ``Tactic.nativeDecide,
  ``Tactic.bvDecide, ``Tactic.bvCheck, ``Tactic.bvTrace, ``Tactic.Grind.bvDecide, ``Tactic.Grind.bvCheck, ``Tactic.Grind.bvTrace,
  `Lean.Parser.Tactic.epr, `Lean.Parser.Tactic.trace, `Mathlib.Tactic.successIfFailWithMsg, `plausibleSyntax,
  `Mathlib.Meta.eval_expr, `Mathlib.Tactic.Sat.termFrom_lrat___, `Inclusion.inclusion, `Inclusion.inclusion?,
  `Inclusion.dyadicInterval, `Inclusion.dyadicInterval?, `Mathlib.Tactic.Conv.convRun_conv_, `Aesop.Frontend.tacticForward____,
  `Aesop.Frontend.tacticForward?____, `Aesop.Frontend.Parser.«tactic_clause(Add_)», `Aesop.Frontend.Parser.«tactic_clause(Erase_)»,
  `Aesop.Frontend.Parser.«tactic_clause(Config:=_)», `Aesop.Frontend.Parser.«tactic_clause(Simp_config:=_)»,
  `Aesop.Frontend.Parser.«tactic_clause(Rule_sets:=[_])»,
  `Real.«tacticPi_lower_bound[_,,]», `Real.«tacticPi_upper_bound[_,,]»,
  `Qq.«tacticRun_tacq_=>_», `ProofWidgets.withPanelWidgetsTacticStx, `Aesop.Frontend.saturate, `Aesop.Frontend.saturate?,
  `LeanSearchClient.loogle_term, `LeanSearchClient.search_term, `LeanSearchClient.leansearch_search_term,
  `LeanSearchClient.loogle_tactic, `LeanSearchClient.search_tactic, `LeanSearchClient.leansearch_search_tactic,
  `LeanSearchClient.statesearch_search_tactic]

/-- These leave something open, or change how Lean reads the rest. -/
meta def leaves : List Name := [``Term.sorry, ``Tactic.tacticSorry, ``Tactic.tacticAdmit, ``Tactic.tacticStop_, ``Term.unsafe,
  ``Term.set_option, ``Tactic.set_option, ``Command.computedFields, ``Command.meta]

/-- Whether a setting of a tactic is only a number, a text, or yes and no. A tactic of Mathlib runs what else it could be. -/
meta partial def isSimple : Syntax → Bool
  | .node _ kind args =>
    if kind == ``Term.structInstLVal then args[1]!.getArgs.isEmpty
    else args.all isSimple && [nullKind, numLitKind, strLitKind, ``Term.structInst, ``Term.structInstFields,
      ``Term.structInstField, ``Term.structInstFieldDef, ``Term.optEllipsis].contains kind
  | .ident _ _ name _ => name == `true || name == `false
  | _ => true

/-- The place in the text that this is about. -/
meta def said (stx : Syntax) : String :=
  let text := (stx.getSubstring? false false).map (·.toString) |>.getD ""
  let line := (text.splitOn "\n").head!
  if line.length > 60 then s!"`{line.take 60} ...`" else s!"`{line}`"

meta def firstWord (stx : Syntax) : String :=
  match stx.getHead? with
  | some (.atom _ text) => text.trimAscii.toString
  | some (.ident _ text ..) => text.toString
  | _ => ""

/-- Why Lean must not go on with this, if there is a reason. -/
meta def odd? (stx : Syntax) (isStatement : Bool) : Option (Syntax × String) := do
  for part in stx.topDown do
    match part with
    | .node _ kind args =>
      if runs.contains kind || leaves.contains kind then return (part, "has no place here")
      if (kind == ``Tactic.valConfigItem || kind == ``Tactic.config) && !isSimple part[3] then
        return (part, "can only have numbers, true and false in it here")
      if kind == ``Command.declModifiers then
        for one in args do for one in one.getArgs do
          unless modifiers.contains one.getKind do return (one, "has no place in definitions")
      -- The commands inside of others.
      let inner := if kind == ``Command.in then #[part[0], part[2]] else if kind == ``Command.mutual then part[1].getArgs else #[]
      if let some one := inner.find? (!commands.contains ·.getKind) then return (one, "has no place in definitions")
      if kind == ``Command.declaration && !declarations.contains part[1].getKind then
        return (part[1], "has no place in definitions")
      if kind == ``Term.attrInstance && !attributes.contains (firstWord part[1]) then
        return (part, "is an attribute that has no place in definitions")
      -- `let +zeta _ := own` and `zeta% (let _ := own; ...)` put an instance in the place of the usual one, and nothing of that is left.
      if isStatement && kind == ``Term.letConfig && part.getArgs.any (!·.getArgs.isEmpty) then
        return (part, "has no place in a statement")
    | .atom info _ | .ident info .. =>
      -- As in `decide +native`, which believes a program.
      if part.getId == `native then return (part, "has no place here")
      let word := match part with | .atom _ word => word | _ => ""
      if isStatement && word.endsWith "%" && word.any (·.isAlpha) then return (part, "has no place in a statement")
      if isStatement then
        if let .original before _ after _ := info then
          if (before.toString ++ after.toString).toList.any (!·.isWhitespace) then return (part, "stands beside a comment")
    | .missing => return (part, "is not complete")
  none

/-- Takes away what would run something, for the case that a macro of a library leads to it. -/
meta def disarm (env : Environment) : Environment :=
  let take {γ} (attr : KeyedDeclsAttribute γ) (env : Environment) : Environment :=
    let names := runs.flatMap fun kind => (attr.getEntries env kind).map (·.declName)
    if names.isEmpty then env else attr.ext.modifyState env fun s => { s with erased := names.foldl (·.insert ·) s.erased }
  take macroAttribute (take Tactic.tacticElabAttribute (take Term.termElabAttribute env))

/-- Whether the model has defined this, here or in the definitions for this statement. -/
meta def isOurs (env : Environment) (name : Name) : Bool :=
  let env := env.setExporting false
  (env.getModuleIdxFor? name).all (env.header.moduleNames[·]! == `Main)

/-- What no other module has. -/
meta def news (env : Environment) : Array (Name × ConstantInfo) :=
  (env.setExporting false).constants.foldStage2 (fun all name info => all.push (name, info)) #[]

/-- With an instance of one of these, Lean puts something else in the place of what stands in the statement: a number of another kind,
a function or a type. For a type that they do not know, Lean and Mathlib have no others that lead away from it. Whoever changes the
version has to look for them again. -/
meta def coercions : List Name := [``Coe, ``CoeTC, ``CoeOut, ``CoeOTC, ``CoeHead, ``CoeHTC, ``CoeTail, ``CoeHTCT, ``CoeDep, ``CoeT,
  ``CoeFun, ``CoeSort, `DFunLike, `SetLike, `EquivLike, `RKHS]

/-- The classes that a class of its own is made of. -/
meta def parents (env : Environment) (name : Name) : Array StructureParentInfo :=
  if isStructure env name then getStructureParentInfo env name |>.filter (isClass env ·.structName) else #[]

/-- What Lean takes for this by itself, if only what stands in `[...]` counts besides the library and the definitions. What has
got near it in another way does not count, as with `let _ := own`. -/
meta def usual? (type : Expr) : MetaM (Option Expr) := do
  let given ← (← Meta.getLocalInstances).filterM fun one => return (← one.fvar.fvarId!.getDecl).binderInfo.isInstImplicit
  try
    Meta.withLCtx (← getLCtx) given do
      match ← Meta.trySynthInstance type with
      | .some one => some <$> instantiateMVars one
      | _ => return none
  catch _ => return none

/-- Whether this is that one. Nothing if there is none. -/
meta def isUsual? (one type : Expr) : MetaM (Option Bool) := do
  let some usual ← usual? type | return none
  try return some (← Meta.withNewMCtxDepth <| Meta.withReducibleAndInstances <| Meta.isDefEq usual one)
  catch _ => return some false

/-- Why an instance has no place here, if there is a reason. It could change what the statement says about something that is not
defined here, and nobody would see that. So it has to be for a type of its own, and none is a coercion. It is not enough that
something of its own is a part of the type: with an own `<` on `Fin five`, `a < a` would look like the usual one. `type` is what
this one is for. A class of its own can lead to one of a library, as a ring does to its sum, and then that counts. What a class only
gives as an answer does not count, as `HAdd Nat Nat Own` is about `Nat`, and neither does what Lean does not look at when it
chooses. In a statement about every `α`, that is as good as a type of its own, as long as nothing else is known about `α` that this
one would take the place of. But an instance that is for every `α` itself is for all others too: those are `bound`. -/
meta partial def oddity? (env : Environment) (isStatement : Bool) (one type : Expr) (bound : Array Expr := #[]) :
    MetaM (Option String) :=
  Meta.forallTelescopeReducing type fun vars type => do
    let foreign := "is for something that is not defined here, so it could change what the statement says. A type such as `Fin five` or \
      `List Own` needs a name of its own for that, by a `def`."
    -- As Lean looks for it, so that no short name stands for a class.
    let type ← Meta.whnfR type
    let (one, bound) := (mkAppN one vars, bound ++ vars)
    let isOwn := fun
      | .const name _ => isOurs env name
      | .fvar id _ => isStatement && !bound.contains (.fvar id)
      | _ => false
    let .const name levels := type.getAppFn | return foreign
    let args := type.getAppArgs
    if isOurs env name then
      return ← (parents env name).findSomeM? fun parent => do
        let one := mkApp (mkAppN (.const parent.projFn levels) args) one
        oddity? env isStatement one (← Meta.inferType one) bound
    if coercions.contains name then
      return "is a coercion, so the statement could say something that nobody sees there. Write out the function that it stands for."
    let mut (wanted, hasAnswer) := ((← getConstInfo name).type, false)
    -- Two proofs of the same are the same, and so are two ways to decide it.
    let isOne := name == ``Decidable || (← Meta.isProp type)
    for arg in args do
      let (kind, info) := (wanted.bindingDomain!, wanted.bindingInfo!)
      wanted := wanted.bindingBody!
      if kind.isOutParam || kind.isSemiOutParam then hasAnswer := true
      else if info.isInstImplicit || (← Meta.isProof arg) || !info.isExplicit && !(← Meta.isType arg) then continue
      else if (← Meta.DiscrTree.mkPath arg)[0]?.any isOwn then
        return if isStatement && !isOne && (← isUsual? one type) == some false then
          some "is not the one that stands for this elsewhere, so the statement could say something else than people read there. Give the type a \
            name of its own for that, by a `def`."
        else none
    return if name == ``Decidable || !hasAnswer && isOne then none else foreign

/-- The first of these that is such an instance, and why. -/
meta def foreign? (env : Environment) (names : Array Name) : MetaM (Option (Name × String)) := do
  let all := (Meta.instanceExtension.getState (genRecorded := true) env).instanceNames
  names.findSomeM? fun name => do
    -- That a class has a parent matters only for its instances.
    if !all.contains name || (parents env name.getPrefix).any (·.projFn == name) then return none
    let info ← getConstInfo name
    return (← oddity? env false (.const name (info.levelParams.map .param)) info.type).map (name, ·)

/-- The last part of the word that a type begins with, as it is written: `Add` for `∀ i, Foo.Add (G i)`. -/
meta partial def written : Syntax → Name
  | .ident _ _ name _ => name.eraseMacroScopes.componentsRev.headD .anonymous
  | .node _ kind args =>
    if [``Term.forall, ``Term.depArrow, ``Term.arrow].contains kind then written args.back!
    else if [``Term.app, ``Term.explicitUniv].contains kind then written args[0]!
    else if [``Term.paren, ``Term.explicit].contains kind then written args[1]!
    else .anonymous
  | _ => .anonymous

/-- Every name that is bound with its type next to it, and the word that this type begins with: `m` and `Add` for `∃ m : Add ℕ, ...`.
A name that is only `_` is none, and those in `[...]` are all called `[]`. That `(m : Add ℕ)` says it again binds nothing, and what
somebody writes in a proof is about nothing else. -/
meta partial def typed (part : Syntax) (isFun := false) : Array (Name × Name) := Id.run do
  let .node _ kind args := part | return #[]
  if kind == ``Term.byTactic then return #[]
  if kind == ``Term.instBinder then return #[(`«[]», written args[2]!)] ++ typed args[2]!
  let rec names : Syntax → Array Name
    | .ident _ _ name _ => #[name.eraseMacroScopes]
    | .node _ kind args =>
      if kind == ``Term.hole then #[.anonymous] else if [nullKind, ``binderIdent].contains kind then args.flatMap names else #[]
    | _ => #[]
  let rec type? (part : Syntax) : Option Syntax :=
    if [nullKind, ``Term.typeSpec].contains part.getKind then if part[0].isToken ":" then some part[1] else type? part[0] else none
  let binds := isFun && kind == ``Term.typeAscription || !(`Lean.Parser).isPrefixOf kind ||
    [``Term.forall, ``Term.basicFun, ``Term.explicitBinder, ``Term.implicitBinder, ``Term.strictImplicitBinder].contains kind
  let mut all := #[]
  for at' in [0:args.size] do
    let next := args[at']!
    if binds then
      let type := if next.isToken ":" then args[at' + 1]? else type? next
      if let some type := type then
        let type := if type.isOfKind nullKind then type[0] else type
        all := all ++ (args.extract 0 at' |>.flatMap names).map (·, written type)
    all := all ++ if kind == ``Term.basicFun && at' == 0 then next.getArgs.flatMap (typed · true) else typed next
  return all

/-- The same for what Lean has made of the text, as often as it is there. A type that begins with a variable could be any. -/
meta partial def bound (part : Expr) : StateM (Std.HashMap ExprStructEq (Array (Name × Name))) (Array (Name × Name)) := do
  if let some all := (← get)[ExprStructEq.mk part]? then return all
  let all ← match part with
    | .lam name type body info | .forallE name type body info => do
      let all := (← bound type) ++ (← bound body)
      -- `Add ℕ → True` has a name for that as well, and nothing in there knows it.
      if part.isForall && name.hasMacroScopes && name.eraseMacroScopes == `a && !body.hasLooseBVar 0 then pure all
      else
        let name := if info.isInstImplicit then `«[]» else if name.hasMacroScopes then .anonymous else name
        let kind := match type.getForallBody.consumeMData.getAppFn with
          | .const name _ => name.componentsRev.headD .anonymous
          | _ => `«_»
        pure (all.push (name, kind))
    | .letE _ type value body _ => return (← bound type) ++ (← bound value) ++ (← bound body)
    | .app one other => return (← bound one) ++ (← bound other)
    | .mdata _ one | .proj _ _ one => bound one
    | _ => return #[]
  let all := all.extract 0 10001
  modify (·.insert ⟨part⟩ all)
  return all

/-- The class of the first instance that the statement itself brings in and that has no place there, and why. With
`class Own extends Add ℕ` or `def own : Add ℕ`, every sum behind `∃ _ : Own` or `let _ := own` is another one, and nobody sees that.
One of the library is fine if people can read right there what it is, as in `∃ _ : Add ℕ`. It does not help that this stands
somewhere else. What stands behind a function or a pattern of the model has a type that only Lean sees. -/
meta def brought? (env : Environment) (term : Syntax) (statement : Expr) : MetaM (Option (Name × String)) := do
  let hasOwn (part : Expr) := part.getUsedConstants.any (isOurs env)
  -- What the names of a `let` stand for.
  let whole (part : Expr) : MetaM Expr := Core.transform part (pre := fun
    | .fvar id => return match (← id.getDecl).value? true with | some value => .visit value | none => .continue
    | _ => return .continue)
  -- Whether this comes out of something that nobody can see from the type, as `pair.1` for some `pair`.
  let isLoose (part type : Expr) : MetaM Bool := do
    let ids := (collectFVars {} part).fvarIds.filter (!type.containsFVar ·)
    ids.anyM fun id => return !(← id.getDecl).binderInfo.isInstImplicit && !(← Meta.isProof (.fvar id))
  let (typed, bound) := (typed term, (bound statement).run' {} |>.run)
  -- Whether the text gives this name such a type every time.
  let isTyped (name kind : Name) := bound.size ≤ 10000 &&
    bound.countP (fun one => one.1 == name && (one.2 == kind || one.2 == `«_»)) ≤ typed.count (name, kind)
  let look (canBeWritten : Bool) (vars : Array Expr) (_ : Expr) := vars.findSomeM? fun one => do
    let decl ← one.fvarId!.getDecl
    if (← Meta.isClass? decl.type).isNone then return none
    let name := decl.type.getForallBody.consumeMData.getAppFn.constName?.getD .anonymous
    if let some value := decl.value? true then
      let value ← whole value
      let type ← Meta.whnfR (← Meta.inferType value)
      if !hasOwn value && !hasOwn decl.type && !(← isLoose value type) then return none
      if (← isUsual? value type) == some true then return none
      return (← oddity? env true value type).map (name, ·)
    let called := if decl.binderInfo.isInstImplicit then `«[]» else if decl.userName.hasMacroScopes then .anonymous else decl.userName
    let hasName := isTyped called (name.componentsRev.headD .anonymous)
    if canBeWritten && !hasOwn decl.type && hasName then return none
    return (← oddity? env true one decl.type).map (name, ·)
  -- The first two leave nothing behind but the instance itself, in the place of the usual one, and so do some tactics:
  -- `by generalize own = m; exact ...`.
  let isPutIn := term.find? (fun part => ["letI", "haveI", "by"].any part.isToken) |>.isSome
  let found ← IO.mkRef none
  Meta.forEachExpr' statement fun part => do
    if (← found.get).isSome then return false
    if isPutIn then
      if let some name ← Meta.isClass? (← Meta.inferType part) then
        let part ← whole part
        let type ← Meta.whnfR (← Meta.inferType part)
        -- What still lacks something is not there on its own, only in what it is a part of.
        if !type.isForall && (hasOwn part || (← isLoose part type)) && (← isUsual? part type) != some true then
          if let some why ← oddity? env true part type then
            found.set (name, why)
            return false
      -- No matter how something is proven, the statement says the same.
      if ← Meta.isProof part then return false
    found.set <| ← match part with
      | .lam .. | .letE .. => Meta.lambdaLetTelescope part (look true)
      | .forallE .. => Meta.forallTelescope part (look true)
      | .app .. =>
        if part.getAppFn.constName?.any (isOurs env) then part.getAppArgs.findSomeM? (Meta.lambdaTelescope · (look false))
        else pure none
      | _ => pure none
    return true
  found.get

/-- The names that this command gives, as they stand there. What Lean adds to that by itself has no place in the text. Those of
theorems count too: `Real.pi = Real.e` is true if both are proofs of `True`. -/
meta def named (command : Syntax) (added : Array Name) : Array String := Id.run do
  let mut all := #[]
  for part in command.topDown do
    if part.isOfKind ``Command.declId then
      let written := part[0].getId.replacePrefix `_root_ .anonymous
      for name in added do
        let own := privateToUserName name
        if written.isSuffixOf own then all := all.push own.toString
  return all

public meta unsafe def main (args : List String) : IO UInt32 := do
  let [setup, file, part] := args | throw <| .userError "a setup, a file and what is in it"
  let isStatement := part == "statement"
  let setup ← ModuleSetup.load setup
  let text ← IO.FS.readFile file
  let input := mkInputContext text file
  let context : Command.Context := { fileName := file, fileMap := input.fileMap, snap? := none, cancelTk? := none }
  let tell (messages : MessageLog) : IO UInt32 := do
    for one in messages.toList do IO.println (← one.toJson).compress
    return 1
  let refuse (pos : String.Pos.Raw) (why : String) : IO UInt32 :=
    tell (MessageLog.empty.add { fileName := file, pos := input.fileMap.toPosition pos, data := why })
  let (header, state, messages) ← parseHeader input
  enableInitializersExecution
  let options := Elab.async.set setup.options.toOptions false
  let (env, messages) ← processHeaderCore 0 (headerToImports header) true options messages input (mainModule := setup.name)
    (arts := setup.importArts)
  if messages.hasErrors then return ← tell messages
  let elaborate {α} (action : Command.CommandElabM α) (state : Command.State) : IO (α × Command.State) := do
    match ← (action context |>.run { state with env := disarm state.env }).toIO' with
    | .ok done => return done
    | .error error => throw <| .userError (← error.toMessageData.toString)
  let mut all := { Command.mkState env {} options with infoState.enabled := false }
  -- The first line is Lemma's own. It ends there, or a word at the beginning of a statement would be the name of its section.
  let own := mkInputContext ((text.splitOn "\n").head! ++ "\n") file
  let (command, place, _) := parseCommand own { env, options } state {}
  (_, all) ← elaborate (Command.elabCommandTopLevel command) all
  let mut place := place
  let mut (seen, words) : NameSet × Array String := ({}, #[])
  repeat
    let start := place.pos
    let scope := all.scopes.head!
    let known : ParserModuleContext := { env := all.env, options := scope.opts, currNamespace := scope.currNamespace, openDecls := scope.openDecls }
    if isStatement then
      let read := (andthenFn whitespace (categoryParserFn `term)).run input known (getTokenTable known.env)
        { cache := initCacheForInput input.inputString, pos := start }
      if let some (pos, _, error) := read.allErrors[0]? then return ← refuse pos (toString error)
      unless input.atEnd read.pos do return ← refuse read.pos "The statement is one term, and that ends before this."
      let term := read.stxStack.back
      if (start.extract input.inputString (term.getPos?.getD start)).toList.any (!·.isWhitespace) then
        return ← refuse start "The statement begins with a comment."
      if let some (stx, why) := odd? term true then return ← refuse (stx.getPos?.getD start) s!"{said stx} {why}."
      (_, all) ← elaborate (state := all) do
        Command.elabCommandTopLevel (← `(command| theorem $(mkIdent `lemma_check):ident : ($(⟨term⟩)) := sorry))
      if let some made := all.env.find? `lemma_check then
        let (odd, _) ← elaborate (Command.liftTermElabM (brought? all.env term made.type)) all
        if let some (name, why) := odd then return ← refuse start s!"The statement brings in an instance of {name} that {why}"
      break
    let (command, next, messages) := parseCommand input known place {}
    if messages.hasErrors then return ← tell messages
    -- An `import` or `#exit` would be an end for Lean as well, and what comes after that would be shown and not read.
    if command.isOfKind ``Command.eoi then break
    let start := command.getPos?.getD start
    unless commands.contains command.getKind do return ← refuse start s!"{said command} has no place in definitions."
    if let some (stx, why) := odd? command false then return ← refuse (stx.getPos?.getD start) s!"{said stx} {why}."
    (_, all) ← elaborate (Command.elabCommandTopLevel command) all
    if all.messages.hasErrors then return ← tell all.messages
    if all.scopes.length < 2 then return ← refuse start "This `end` has nothing to end."
    let added := (news all.env).map (·.1) |>.filter (!seen.contains ·)
    seen := added.foldl (·.insert ·) seen
    let env := all.env
    let (odd, _) ← elaborate (Command.liftTermElabM (foreign? env added)) all
    if let some (name, why) := odd then return ← refuse start s!"The instance {name} {why}"
    words := words ++ named command added
    place := next
  if all.messages.hasErrors then return ← tell all.messages
  if !isStatement && all.scopes.length > 2 then return ← refuse place.pos "Something is still open at the end of the definitions."
  -- Now what Lean has made of it.
  let env := all.env
  for (name, info) in news env do
    if isStatement != ((privateToUserName name).getRoot == `lemma_check || isStatement && isReservedName env name) then
      return ← refuse 0 s!"Lean has made something with the name {name} here."
    let value := if name == `lemma_check then none else info.value? (allowOpaque := true)
    let used := info.type.getUsedConstants ++ ((value.map (·.getUsedConstants)).getD #[])
    if info matches .axiomInfo _ || used.contains ``sorryAx then
      return ← refuse 0 s!"What Lean has made of {name} here is not complete, or somebody would have to believe it."
    -- What the statement says with words of the model, also where nobody has written these, such as the type of a number that has a
    -- sum of its own.
    if isStatement then
      for one in used.map privateToUserName, given in used do
        if isOurs env given && one.getRoot != `lemma_check && !words.contains one.toString then words := words.push one.toString
  writeModule env s!"{setup.name}.olean"
  IO.println (Json.mkObj [("defined", toJson words)]).compress
  return 0
