//! Zero-dependency proc-macro state-machine compiler for `durable_flow!` and
//! `#[durable_dialog(...)]`.
//!
//! Compiles linear Rust control flow (`let`, `if`/`else`, `match`, `loop`/`while`,
//! `break`/`continue`, `return`) with explicit suspension points (`wait_text!`,
//! `wait_action!`, `awakeable!`, `try_awakeable!`, `step!`, `sleep!`) into a
//! versioned, JSON-serializable [`relega_flow::DurableMachine`] with zero closures
//! or suspended futures persisted to storage.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::mem::take;

use proc_macro::{Delimiter, Group, Spacing, Span, TokenStream, TokenTree};

use crate::{Error, is_ident, parse_string_literal};

#[derive(Clone)]
struct FlowConfig {
    name: Option<String>,
    version: Option<u32>,
    migrate_fn: Option<String>,
    crate_path: String,
    struct_name: Option<String>,
}

impl Default for FlowConfig {
    fn default() -> Self {
        Self {
            name: None,
            version: None,
            migrate_fn: None,
            crate_path: String::from("::relega_flow"),
            struct_name: None,
        }
    }
}

struct ParsedFn {
    vis: String,
    fn_name: String,
    fn_span: Span,
    ctx_ident: String,
    deps_ty: String,
    output_ty: String,
    error_ty: String,
    config: FlowConfig,
    body: Vec<TokenTree>,
}

#[derive(Clone)]
enum SuspendCall {
    WaitText {
        prompt: Option<String>,
        timeout_ms: Option<String>,
    },
    WaitAction {
        prompt: Option<String>,
        actions: Vec<String>,
        timeout_ms: Option<String>,
    },
    Awakeable {
        tag: String,
        timeout_ms: Option<String>,
        fallible: bool,
    },
    Step {
        step_id: String,
        idempotent: bool,
        body: String,
    },
    Sleep {
        duration_ms: String,
    },
}

enum Stmt {
    LetTyped {
        name: String,
        ty: String,
        init: String,
    },
    LetSuspend {
        name: String,
        ty: String,
        call: SuspendCall,
    },
    Suspend(SuspendCall),
    If {
        cond: String,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    Match {
        scrutinee: String,
        arms: Vec<(String, Vec<Stmt>)>,
    },
    While {
        cond: String,
        body: Vec<Stmt>,
    },
    Loop {
        body: Vec<Stmt>,
    },
    Break,
    Continue,
    Return(String),
    Raw(String),
}

struct CompiledBlock {
    pc: String,
    live_in: Vec<String>,
    code: String,
}

struct Compiler {
    next_id: usize,
    ctx_ident: String,
    crate_path: String,
    pc_enum: String,
    vars: BTreeMap<String, String>,
    blocks: Vec<CompiledBlock>,
}

impl Compiler {
    fn new(ctx_ident: String, crate_path: String, pc_enum: String) -> Self {
        Self {
            next_id: 1,
            ctx_ident,
            crate_path,
            pc_enum,
            vars: BTreeMap::new(),
            blocks: Vec::new(),
        }
    }

    fn fresh_pc(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("{prefix}{id}")
    }

    fn declare_var(&mut self, name: &str, ty: &str) -> Result<(), Error> {
        if let Some(existing) = self.vars.get(name) {
            if existing != ty {
                return Err((
                    Span::call_site(),
                    "durable_flow! variable redeclared with a different type; use distinct variable names",
                ));
            }
            return Ok(());
        }
        self.vars.insert(name.to_owned(), ty.to_owned());
        Ok(())
    }

    fn filter_live(live: &[String], needed: &BTreeSet<String>) -> Vec<String> {
        live.iter()
            .filter(|v| needed.contains(v.as_str()))
            .cloned()
            .collect()
    }

    fn emit_save_vars(buf: &mut String, live: &[String]) {
        for var in live {
            let _ = writeln!(buf, "state.vars.{var} = Some({var});");
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "structured CFG lowering across all Rust control-flow statement kinds"
    )]
    fn lower_block(
        &mut self,
        entry_pc: String,
        stmts: &[Stmt],
        mut live: Vec<String>,
        fallthrough_pc: &str,
        fallthrough_live: &[String],
        loop_ctx: Option<&(String, String, Vec<String>)>,
    ) -> Result<(), Error> {
        let mut cur_pc = entry_pc;
        let mut cur_live_in = live.clone();
        let mut buf = String::new();
        let mut terminated = false;

        for (idx, stmt) in stmts.iter().enumerate() {
            let remaining = &stmts[idx + 1..];
            match stmt {
                Stmt::Raw(raw) => {
                    let _ = writeln!(buf, "{raw}");
                }
                Stmt::LetTyped { name, ty, init } => {
                    self.declare_var(name, ty)?;
                    let _ = writeln!(buf, "let mut {name}: {ty} = {init};");
                    if !live.iter().any(|v| v == name) {
                        live.push(name.clone());
                    }
                }
                Stmt::Return(expr) => {
                    let _ = writeln!(buf, "let __ret: Result<_, _> = {expr};");
                    let _ = writeln!(buf, "state.pc = {}::Done;", self.pc_enum);
                    let _ = writeln!(
                        buf,
                        "return __ret.map({}::MachineStep::Complete);",
                        self.crate_path
                    );
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: buf,
                    });
                    return Ok(());
                }
                Stmt::Break => {
                    let Some((_, exit_pc, loop_live)) = loop_ctx else {
                        return Err((Span::call_site(), "`break` outside of `loop` or `while`"));
                    };
                    Self::emit_save_vars(&mut buf, loop_live);
                    let _ = writeln!(buf, "state.pc = {}::{exit_pc};", self.pc_enum);
                    let _ = writeln!(buf, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: buf,
                    });
                    return Ok(());
                }
                Stmt::Continue => {
                    let Some((head_pc, _, loop_live)) = loop_ctx else {
                        return Err((Span::call_site(), "`continue` outside of `loop` or `while`"));
                    };
                    Self::emit_save_vars(&mut buf, loop_live);
                    let _ = writeln!(buf, "state.pc = {}::{head_pc};", self.pc_enum);
                    let _ = writeln!(buf, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: buf,
                    });
                    return Ok(());
                }
                Stmt::LetSuspend { name, ty, call } => {
                    self.declare_var(name, ty)?;
                    let resume_pc = self.fresh_pc("Resume");
                    let next_pc = if remaining.is_empty() {
                        fallthrough_pc.to_owned()
                    } else {
                        self.fresh_pc("Next")
                    };
                    let mut live_after = live.clone();
                    if !live_after.iter().any(|v| v == name) {
                        live_after.push(name.clone());
                    }
                    self.emit_suspend_transition(
                        &mut buf,
                        &cur_pc,
                        &cur_live_in,
                        &live,
                        &resume_pc,
                        &next_pc,
                        Some((name, ty)),
                        call,
                    );
                    if remaining.is_empty() {
                        terminated = true;
                        break;
                    }
                    cur_pc = next_pc;
                    live = live_after;
                    cur_live_in.clone_from(&live);
                    buf = String::new();
                }
                Stmt::Suspend(call) => {
                    let resume_pc = self.fresh_pc("Resume");
                    let next_pc = if remaining.is_empty() {
                        fallthrough_pc.to_owned()
                    } else {
                        self.fresh_pc("Next")
                    };
                    self.emit_suspend_transition(
                        &mut buf,
                        &cur_pc,
                        &cur_live_in,
                        &live,
                        &resume_pc,
                        &next_pc,
                        None,
                        call,
                    );
                    if remaining.is_empty() {
                        terminated = true;
                        break;
                    }
                    cur_pc = next_pc;
                    cur_live_in.clone_from(&live);
                    buf = String::new();
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    let join_pc = if remaining.is_empty() {
                        fallthrough_pc.to_owned()
                    } else {
                        self.fresh_pc("Join")
                    };
                    let then_pc = self.fresh_pc("Then");
                    let else_pc = if else_body.is_empty() {
                        join_pc.clone()
                    } else {
                        self.fresh_pc("Else")
                    };
                    let mut needed = BTreeSet::new();
                    collect_used_idents_in_stmts(then_body, &mut needed);
                    collect_used_idents_in_stmts(else_body, &mut needed);
                    collect_used_idents_in_stmts(remaining, &mut needed);
                    for v in fallthrough_live {
                        needed.insert(v.clone());
                    }
                    if let Some((_, _, loop_live)) = loop_ctx {
                        for v in loop_live {
                            needed.insert(v.clone());
                        }
                    }
                    let branch_live = Self::filter_live(&live, &needed);
                    let _ = writeln!(buf, "let __cond = ({cond});");
                    Self::emit_save_vars(&mut buf, &branch_live);
                    let _ = writeln!(
                        buf,
                        "state.pc = if __cond {{ {}::{then_pc} }} else {{ {}::{else_pc} }};",
                        self.pc_enum, self.pc_enum
                    );
                    let _ = writeln!(buf, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: take(&mut buf),
                    });
                    let save_out = if remaining.is_empty() {
                        fallthrough_live
                    } else {
                        &branch_live
                    };
                    self.lower_block(
                        then_pc,
                        then_body,
                        branch_live.clone(),
                        &join_pc,
                        save_out,
                        loop_ctx,
                    )?;
                    if !else_body.is_empty() {
                        self.lower_block(
                            else_pc,
                            else_body,
                            branch_live.clone(),
                            &join_pc,
                            save_out,
                            loop_ctx,
                        )?;
                    }
                    if remaining.is_empty() {
                        terminated = true;
                        break;
                    }
                    cur_pc = join_pc;
                    live = branch_live;
                    cur_live_in.clone_from(&live);
                    buf = String::new();
                }
                Stmt::Match { scrutinee, arms } => {
                    let join_pc = if remaining.is_empty() {
                        fallthrough_pc.to_owned()
                    } else {
                        self.fresh_pc("MatchJoin")
                    };
                    let mut arm_pcs = Vec::with_capacity(arms.len());
                    for _ in arms {
                        arm_pcs.push(self.fresh_pc("MatchArm"));
                    }
                    let _ = writeln!(buf, "let __match_next = match {scrutinee} {{");
                    for ((pat, _), arm_pc) in arms.iter().zip(&arm_pcs) {
                        let _ = writeln!(buf, "    {pat} => {}::{arm_pc},", self.pc_enum);
                    }
                    let _ = writeln!(buf, "}};");
                    Self::emit_save_vars(&mut buf, &live);
                    let _ = writeln!(buf, "state.pc = __match_next;");
                    let _ = writeln!(buf, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: take(&mut buf),
                    });
                    let save_out = if remaining.is_empty() {
                        fallthrough_live
                    } else {
                        &live
                    };
                    for ((_, arm_stmts), arm_pc) in arms.iter().zip(arm_pcs) {
                        self.lower_block(
                            arm_pc,
                            arm_stmts,
                            live.clone(),
                            &join_pc,
                            save_out,
                            loop_ctx,
                        )?;
                    }
                    if remaining.is_empty() {
                        terminated = true;
                        break;
                    }
                    cur_pc = join_pc;
                    cur_live_in.clone_from(&live);
                    buf = String::new();
                }
                Stmt::While { cond, body } => {
                    let head_pc = self.fresh_pc("WhileHead");
                    let body_pc = self.fresh_pc("WhileBody");
                    let exit_pc = if remaining.is_empty() {
                        fallthrough_pc.to_owned()
                    } else {
                        self.fresh_pc("WhileExit")
                    };
                    Self::emit_save_vars(&mut buf, &live);
                    let _ = writeln!(buf, "state.pc = {}::{head_pc};", self.pc_enum);
                    let _ = writeln!(buf, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: take(&mut buf),
                    });
                    let mut head_code = String::new();
                    let _ = writeln!(head_code, "let __cond = ({cond});");
                    Self::emit_save_vars(&mut head_code, &live);
                    let _ = writeln!(
                        head_code,
                        "state.pc = if __cond {{ {}::{body_pc} }} else {{ {}::{exit_pc} }};",
                        self.pc_enum, self.pc_enum
                    );
                    let _ = writeln!(head_code, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: head_pc.clone(),
                        live_in: live.clone(),
                        code: head_code,
                    });
                    let inner_loop = (head_pc.clone(), exit_pc.clone(), live.clone());
                    self.lower_block(
                        body_pc,
                        body,
                        live.clone(),
                        &head_pc,
                        &live,
                        Some(&inner_loop),
                    )?;
                    if remaining.is_empty() {
                        terminated = true;
                        break;
                    }
                    cur_pc = exit_pc;
                    cur_live_in.clone_from(&live);
                    buf = String::new();
                }
                Stmt::Loop { body } => {
                    let head_pc = self.fresh_pc("LoopHead");
                    let exit_pc = if remaining.is_empty() {
                        fallthrough_pc.to_owned()
                    } else {
                        self.fresh_pc("LoopExit")
                    };
                    Self::emit_save_vars(&mut buf, &live);
                    let _ = writeln!(buf, "state.pc = {}::{head_pc};", self.pc_enum);
                    let _ = writeln!(buf, "continue;");
                    self.blocks.push(CompiledBlock {
                        pc: cur_pc.clone(),
                        live_in: cur_live_in.clone(),
                        code: take(&mut buf),
                    });
                    let inner_loop = (head_pc.clone(), exit_pc.clone(), live.clone());
                    self.lower_block(
                        head_pc.clone(),
                        body,
                        live.clone(),
                        &head_pc,
                        &live,
                        Some(&inner_loop),
                    )?;
                    if remaining.is_empty() {
                        terminated = true;
                        break;
                    }
                    cur_pc = exit_pc;
                    cur_live_in.clone_from(&live);
                    buf = String::new();
                }
            }
        }

        if !terminated {
            Self::emit_save_vars(&mut buf, fallthrough_live);
            let _ = writeln!(buf, "state.pc = {}::{fallthrough_pc};", self.pc_enum);
            let _ = writeln!(buf, "continue;");
            self.blocks.push(CompiledBlock {
                pc: cur_pc,
                live_in: cur_live_in,
                code: buf,
            });
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "emits paired suspend/resume CFG blocks for every suspension primitive"
    )]
    fn emit_suspend_transition(
        &mut self,
        buf: &mut String,
        cur_pc: &str,
        cur_live_in: &[String],
        live: &[String],
        resume_pc: &str,
        next_pc: &str,
        bind: Option<(&str, &str)>,
        call: &SuspendCall,
    ) {
        let cp = &self.crate_path;
        let ctx = &self.ctx_ident;
        let pc_enum = &self.pc_enum;
        match call {
            SuspendCall::WaitText { prompt, timeout_ms } => {
                let prompt_expr = prompt
                    .as_deref()
                    .map_or_else(|| String::from("None"), |p| format!("Some(({p}).into())"));
                let timeout_expr = timeout_ms
                    .as_deref()
                    .map_or_else(|| String::from("None"), |t| format!("Some({t})"));
                let _ = writeln!(buf, "let __prompt: Option<String> = {prompt_expr};");
                let _ = writeln!(buf, "let __timeout_ms: Option<u64> = {timeout_expr};");
                Self::emit_save_vars(buf, live);
                let _ = writeln!(buf, "state.pc = {pc_enum}::{resume_pc};");
                let _ = writeln!(
                    buf,
                    "return Ok({cp}::MachineStep::WaitText {{ prompt: __prompt, timeout_ms: __timeout_ms }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: cur_pc.to_owned(),
                    live_in: cur_live_in.to_vec(),
                    code: take(buf),
                });

                let mut resume_code = String::new();
                let _ = writeln!(
                    resume_code,
                    "if let Some({cp}::DurableInput::Text(__txt)) = input.take() {{"
                );
                if let Some((var_name, _)) = bind {
                    let _ = writeln!(resume_code, "    state.vars.{var_name} = Some(__txt);");
                }
                Self::emit_save_vars(&mut resume_code, live);
                let _ = writeln!(resume_code, "    state.pc = {pc_enum}::{next_pc};");
                let _ = writeln!(resume_code, "    continue;");
                let _ = writeln!(resume_code, "}}");
                Self::emit_save_vars(&mut resume_code, live);
                let _ = writeln!(
                    resume_code,
                    "return Ok({cp}::MachineStep::WaitText {{ prompt: None, timeout_ms: None }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: resume_pc.to_owned(),
                    live_in: live.to_vec(),
                    code: resume_code,
                });
            }
            SuspendCall::WaitAction {
                prompt,
                actions,
                timeout_ms,
            } => {
                let prompt_expr = prompt
                    .as_deref()
                    .map_or_else(|| String::from("None"), |p| format!("Some(({p}).into())"));
                let timeout_expr = timeout_ms
                    .as_deref()
                    .map_or_else(|| String::from("None"), |t| format!("Some({t})"));
                let acts_vec = actions
                    .iter()
                    .map(|a| format!("String::from({a})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(buf, "let __prompt: Option<String> = {prompt_expr};");
                let _ = writeln!(buf, "let __actions: Vec<String> = vec![{acts_vec}];");
                let _ = writeln!(buf, "let __timeout_ms: Option<u64> = {timeout_expr};");
                Self::emit_save_vars(buf, live);
                let _ = writeln!(buf, "state.pc = {pc_enum}::{resume_pc};");
                let _ = writeln!(
                    buf,
                    "return Ok({cp}::MachineStep::WaitAction {{ prompt: __prompt, allowed_actions: __actions, timeout_ms: __timeout_ms }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: cur_pc.to_owned(),
                    live_in: cur_live_in.to_vec(),
                    code: take(buf),
                });

                let mut resume_code = String::new();
                let _ = writeln!(
                    resume_code,
                    "if let Some({cp}::DurableInput::Action {{ id: __act_id, .. }}) = input.take() {{"
                );
                if let Some((var_name, _)) = bind {
                    let _ = writeln!(resume_code, "    state.vars.{var_name} = Some(__act_id);");
                }
                Self::emit_save_vars(&mut resume_code, live);
                let _ = writeln!(resume_code, "    state.pc = {pc_enum}::{next_pc};");
                let _ = writeln!(resume_code, "    continue;");
                let _ = writeln!(resume_code, "}}");
                Self::emit_save_vars(&mut resume_code, live);
                let _ = writeln!(
                    resume_code,
                    "return Ok({cp}::MachineStep::WaitAction {{ prompt: None, allowed_actions: Vec::new(), timeout_ms: None }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: resume_pc.to_owned(),
                    live_in: live.to_vec(),
                    code: resume_code,
                });
            }
            SuspendCall::Awakeable {
                tag,
                timeout_ms,
                fallible,
            } => {
                let timeout_expr = timeout_ms
                    .as_deref()
                    .map_or_else(|| String::from("None"), |t| format!("Some({t})"));
                let _ = writeln!(buf, "let __tag: String = ({tag}).into();");
                let _ = writeln!(buf, "let __timeout_ms: Option<u64> = {timeout_expr};");
                let _ = writeln!(
                    buf,
                    "let __awk_id = {ctx}.register_awakeable(__tag.clone(), __timeout_ms).map_err(<Self::Error as From<_>>::from)?;"
                );
                let _ = writeln!(
                    buf,
                    "state.waiting_awakeable = Some(__awk_id.as_str().to_owned());"
                );
                Self::emit_save_vars(buf, live);
                let _ = writeln!(buf, "state.pc = {pc_enum}::{resume_pc};");
                let _ = writeln!(
                    buf,
                    "return Ok({cp}::MachineStep::WaitAwakeable {{ id: __awk_id, tag: __tag, timeout_ms: __timeout_ms }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: cur_pc.to_owned(),
                    live_in: cur_live_in.to_vec(),
                    code: take(buf),
                });

                let mut resume_code = String::new();
                let _ = writeln!(
                    resume_code,
                    "let __awk_id = ::relega_storage::AwakeableId::new(state.waiting_awakeable.clone().unwrap_or_default());"
                );
                if *fallible {
                    let _ = writeln!(resume_code, "match {ctx}.check_awakeable(&__awk_id) {{");
                    let _ = writeln!(resume_code, "    Ok(Some(__val)) => {{");
                    let _ = writeln!(resume_code, "        state.waiting_awakeable = None;");
                    if let Some((var_name, _)) = bind {
                        let _ = writeln!(
                            resume_code,
                            "        state.vars.{var_name} = Some(Ok(__val));"
                        );
                    }
                    Self::emit_save_vars(&mut resume_code, live);
                    let _ = writeln!(resume_code, "        state.pc = {pc_enum}::{next_pc};");
                    let _ = writeln!(resume_code, "        continue;");
                    let _ = writeln!(resume_code, "    }}");
                    let _ = writeln!(resume_code, "    Err(__err) => {{");
                    let _ = writeln!(resume_code, "        state.waiting_awakeable = None;");
                    if let Some((var_name, _)) = bind {
                        let _ = writeln!(
                            resume_code,
                            "        state.vars.{var_name} = Some(Err(__err));"
                        );
                    }
                    Self::emit_save_vars(&mut resume_code, live);
                    let _ = writeln!(resume_code, "        state.pc = {pc_enum}::{next_pc};");
                    let _ = writeln!(resume_code, "        continue;");
                    let _ = writeln!(resume_code, "    }}");
                    let _ = writeln!(resume_code, "    Ok(None) => {{");
                    Self::emit_save_vars(&mut resume_code, live);
                    let _ = writeln!(
                        resume_code,
                        "        return Ok({cp}::MachineStep::WaitAwakeable {{ id: __awk_id, tag: String::new(), timeout_ms: None }});"
                    );
                    let _ = writeln!(resume_code, "    }}");
                    let _ = writeln!(resume_code, "}}");
                } else {
                    let decode_ty = bind.map_or("()", |(_, ty)| ty);
                    let _ = writeln!(
                        resume_code,
                        "match {ctx}.check_awakeable::<{decode_ty}>(&__awk_id) {{"
                    );
                    let _ = writeln!(resume_code, "    Ok(Some(__val)) => {{");
                    let _ = writeln!(resume_code, "        state.waiting_awakeable = None;");
                    if let Some((var_name, _)) = bind {
                        let _ =
                            writeln!(resume_code, "        state.vars.{var_name} = Some(__val);");
                    }
                    Self::emit_save_vars(&mut resume_code, live);
                    let _ = writeln!(resume_code, "        state.pc = {pc_enum}::{next_pc};");
                    let _ = writeln!(resume_code, "        continue;");
                    let _ = writeln!(resume_code, "    }}");
                    let _ = writeln!(resume_code, "    Ok(None) => {{");
                    Self::emit_save_vars(&mut resume_code, live);
                    let _ = writeln!(
                        resume_code,
                        "        return Ok({cp}::MachineStep::WaitAwakeable {{ id: __awk_id, tag: String::new(), timeout_ms: None }});"
                    );
                    let _ = writeln!(resume_code, "    }}");
                    let _ = writeln!(resume_code, "    Err(__err) => {{");
                    let _ = writeln!(resume_code, "        state.waiting_awakeable = None;");
                    let _ = writeln!(resume_code, "        state.pc = {pc_enum}::Done;");
                    let _ = writeln!(resume_code, "        return Err(__err.into());");
                    let _ = writeln!(resume_code, "    }}");
                    let _ = writeln!(resume_code, "}}");
                }
                self.blocks.push(CompiledBlock {
                    pc: resume_pc.to_owned(),
                    live_in: live.to_vec(),
                    code: resume_code,
                });
            }
            SuspendCall::Step {
                step_id,
                idempotent,
                body,
            } => {
                // Transition into dedicated step block so crash recovery / reconciliation re-enters
                // cleanly at the exact `step!` without re-running preceding statements.
                Self::emit_save_vars(buf, live);
                let _ = writeln!(buf, "state.pc = {pc_enum}::{resume_pc};");
                let _ = writeln!(buf, "continue;");
                self.blocks.push(CompiledBlock {
                    pc: cur_pc.to_owned(),
                    live_in: cur_live_in.to_vec(),
                    code: take(buf),
                });

                let decode_ty = bind.map_or("()", |(_, ty)| ty);
                let mut step_code = String::new();
                let _ = writeln!(step_code, "let __step_id: String = ({step_id}).into();");
                let _ = writeln!(step_code, "let __idempotent: bool = {idempotent};");
                let _ = writeln!(
                    step_code,
                    "match {ctx}.check_step::<{decode_ty}>(&__step_id).map_err(<Self::Error as From<_>>::from)? {{"
                );
                let _ = writeln!(step_code, "    {cp}::StepLookup::Completed(__cached) => {{");
                if let Some((var_name, _)) = bind {
                    let _ = writeln!(step_code, "        state.vars.{var_name} = Some(__cached);");
                }
                Self::emit_save_vars(&mut step_code, live);
                let _ = writeln!(step_code, "        state.pc = {pc_enum}::{next_pc};");
                let _ = writeln!(step_code, "        continue;");
                let _ = writeln!(step_code, "    }}");
                let _ = writeln!(
                    step_code,
                    "    {cp}::StepLookup::BlockedByUnknown {{ reason }} => {{"
                );
                Self::emit_save_vars(&mut step_code, live);
                let _ = writeln!(
                    step_code,
                    "        return Ok({cp}::MachineStep::BlockedByUnknown {{ step_id: __step_id, reason }});"
                );
                let _ = writeln!(step_code, "    }}");
                let _ = writeln!(step_code, "    {cp}::StepLookup::Ready => {{");
                let _ = writeln!(
                    step_code,
                    "        {ctx}.begin_step(&__step_id, __idempotent).await.map_err(<Self::Error as From<_>>::from)?;"
                );
                let _ = writeln!(
                    step_code,
                    "        let __step_res: Result<{decode_ty}, _> = async {{ {body} }}.await;"
                );
                let _ = writeln!(step_code, "        match __step_res {{");
                let _ = writeln!(step_code, "            Ok(__val) => {{");
                let _ = writeln!(
                    step_code,
                    "                {ctx}.finish_step(&__step_id, __idempotent, &__val).map_err(<Self::Error as From<_>>::from)?;"
                );
                if let Some((var_name, _)) = bind {
                    let _ = writeln!(
                        step_code,
                        "                state.vars.{var_name} = Some(__val);"
                    );
                }
                Self::emit_save_vars(&mut step_code, live);
                let _ = writeln!(
                    step_code,
                    "                state.pc = {pc_enum}::{next_pc};"
                );
                let _ = writeln!(step_code, "                continue;");
                let _ = writeln!(step_code, "            }}");
                let _ = writeln!(step_code, "            Err(__err) => {{");
                let _ = writeln!(step_code, "                if !__idempotent {{");
                let _ = writeln!(
                    step_code,
                    "                    let __reason = __err.to_string();"
                );
                let _ = writeln!(
                    step_code,
                    "                    {ctx}.mark_step_unknown(&__step_id, __reason.clone());"
                );
                Self::emit_save_vars(&mut step_code, live);
                let _ = writeln!(
                    step_code,
                    "                    return Ok({cp}::MachineStep::BlockedByUnknown {{ step_id: __step_id, reason: __reason }});"
                );
                let _ = writeln!(step_code, "                }}");
                let _ = writeln!(
                    step_code,
                    "                {ctx}.record_step_failed(&__step_id, true, __err.to_string(), true);"
                );
                Self::emit_save_vars(&mut step_code, live);
                let _ = writeln!(step_code, "                return Err(__err);");
                let _ = writeln!(step_code, "            }}");
                let _ = writeln!(step_code, "        }}");
                let _ = writeln!(step_code, "    }}");
                let _ = writeln!(step_code, "}}");
                self.blocks.push(CompiledBlock {
                    pc: resume_pc.to_owned(),
                    live_in: live.to_vec(),
                    code: step_code,
                });
            }
            SuspendCall::Sleep { duration_ms } => {
                let _ = writeln!(buf, "let __duration_ms: u64 = {duration_ms};");
                Self::emit_save_vars(buf, live);
                let _ = writeln!(buf, "state.pc = {pc_enum}::{resume_pc};");
                let _ = writeln!(
                    buf,
                    "return Ok({cp}::MachineStep::Sleep {{ duration_ms: __duration_ms }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: cur_pc.to_owned(),
                    live_in: cur_live_in.to_vec(),
                    code: take(buf),
                });

                let mut resume_code = String::new();
                let _ = writeln!(
                    resume_code,
                    "if let Some({cp}::DurableInput::SleepElapsed {{ .. }}) = input.take() {{"
                );
                Self::emit_save_vars(&mut resume_code, live);
                let _ = writeln!(resume_code, "    state.pc = {pc_enum}::{next_pc};");
                let _ = writeln!(resume_code, "    continue;");
                let _ = writeln!(resume_code, "}}");
                Self::emit_save_vars(&mut resume_code, live);
                let _ = writeln!(
                    resume_code,
                    "return Ok({cp}::MachineStep::Sleep {{ duration_ms: 0 }});"
                );
                self.blocks.push(CompiledBlock {
                    pc: resume_pc.to_owned(),
                    live_in: live.to_vec(),
                    code: resume_code,
                });
            }
        }
    }
}

pub(crate) fn expand_durable_dialog_attr(
    attr: TokenStream,
    item: TokenStream,
) -> Result<TokenStream, Error> {
    let mut config = FlowConfig::default();
    let attr_tokens: Vec<TokenTree> = attr.into_iter().collect();
    parse_config_tokens(&attr_tokens, &mut config)?;
    let item_tokens: Vec<TokenTree> = item.into_iter().collect();
    let parsed = parse_fn_with_config(&item_tokens, config)?;
    compile_parsed_fn(&parsed)
}

pub(crate) fn expand_durable_flow_macro(input: TokenStream) -> Result<TokenStream, Error> {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    let parsed = parse_fn_with_config(&tokens, FlowConfig::default())?;
    compile_parsed_fn(&parsed)
}

#[expect(
    clippy::too_many_lines,
    reason = "emits Vars, Pc, State, Machine struct, and DurableMachine impl in one cohesive unit"
)]
fn compile_parsed_fn(parsed: &ParsedFn) -> Result<TokenStream, Error> {
    let version = parsed.config.version.ok_or((
        parsed.fn_span,
        "durable_flow! / #[durable_dialog] requires an explicit `version = <u32>` (>= 1)",
    ))?;
    if version == 0 {
        return Err((
            parsed.fn_span,
            "durable_flow! / #[durable_dialog] `version` must be >= 1",
        ));
    }
    let flow_name = parsed
        .config
        .name
        .clone()
        .unwrap_or_else(|| parsed.fn_name.clone());
    let struct_name = parsed
        .config
        .struct_name
        .clone()
        .unwrap_or_else(|| to_pascal_case(&parsed.fn_name));
    let vars_struct = format!("{struct_name}Vars");
    let pc_enum = format!("{struct_name}Pc");
    let state_struct = format!("{struct_name}State");
    let cp = parsed.config.crate_path.clone();

    let stmts = parse_stmt_list(&parsed.body)?;
    let mut compiler = Compiler::new(parsed.ctx_ident.clone(), cp.clone(), pc_enum.clone());
    compiler.lower_block(String::from("Start"), &stmts, Vec::new(), "Done", &[], None)?;

    let mut out = String::new();
    let vis = &parsed.vis;

    // 1. Persisted Vars struct
    let _ = writeln!(
        out,
        "#[allow(clippy::all, clippy::pedantic, dead_code, missing_docs)]"
    );
    let _ = writeln!(
        out,
        "#[derive(Clone, Debug, Default, ::serde::Serialize, ::serde::Deserialize)]"
    );
    let _ = writeln!(out, "{vis} struct {vars_struct} {{");
    for (var, ty) in &compiler.vars {
        let _ = writeln!(out, "    #[serde(default)]");
        let _ = writeln!(out, "    pub {var}: Option<{ty}>,");
    }
    let _ = writeln!(out, "}}");

    // 2. Program Counter enum
    let _ = writeln!(
        out,
        "#[allow(clippy::all, clippy::pedantic, dead_code, missing_docs)]"
    );
    let _ = writeln!(
        out,
        "#[derive(Clone, Debug, Default, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]"
    );
    let _ = writeln!(out, "{vis} enum {pc_enum} {{");
    let _ = writeln!(out, "    #[default]");
    let _ = writeln!(out, "    Start,");
    for block in &compiler.blocks {
        if block.pc != "Start" && block.pc != "Done" {
            let _ = writeln!(out, "    {},", block.pc);
        }
    }
    let _ = writeln!(out, "    Done,");
    let _ = writeln!(out, "}}");

    // 3. Serializable State struct
    let _ = writeln!(
        out,
        "#[allow(clippy::all, clippy::pedantic, dead_code, missing_docs)]"
    );
    let _ = writeln!(
        out,
        "#[derive(Clone, Debug, Default, ::serde::Serialize, ::serde::Deserialize)]"
    );
    let _ = writeln!(out, "{vis} struct {state_struct} {{");
    let _ = writeln!(out, "    pub pc: {pc_enum},");
    let _ = writeln!(out, "    #[serde(default)]");
    let _ = writeln!(out, "    pub vars: {vars_struct},");
    let _ = writeln!(out, "    #[serde(default)]");
    let _ = writeln!(out, "    pub waiting_awakeable: Option<String>,");
    let _ = writeln!(out, "}}");

    // 4. Unit Machine struct + constructor fn
    let _ = writeln!(out, "#[allow(missing_docs)]");
    let _ = writeln!(out, "#[derive(Clone, Copy, Debug, Default)]");
    let _ = writeln!(out, "{vis} struct {struct_name};");
    let _ = writeln!(
        out,
        "#[allow(clippy::all, clippy::pedantic, dead_code, missing_docs)]"
    );
    let _ = writeln!(
        out,
        "{vis} const fn {}() -> {struct_name} {{ {struct_name} }}",
        parsed.fn_name
    );

    // 5. DurableMachine impl
    let _ = writeln!(
        out,
        "#[allow(clippy::all, clippy::pedantic, unused_mut, unused_variables, unused_assignments, dead_code)]"
    );
    let _ = writeln!(out, "impl {cp}::DurableMachine for {struct_name} {{");
    let _ = writeln!(out, "    const NAME: &'static str = {flow_name:?};");
    let _ = writeln!(out, "    const VERSION: u32 = {version};");
    let _ = writeln!(out, "    type State = {state_struct};");
    let _ = writeln!(out, "    type Output = {};", parsed.output_ty);
    let _ = writeln!(out, "    type Deps = {};", parsed.deps_ty);
    let _ = writeln!(out, "    type Error = {};", parsed.error_ty);
    let _ = writeln!(out, "    fn initial_state() -> Self::State {{");
    let _ = writeln!(out, "        {state_struct}::default()");
    let _ = writeln!(out, "    }}");
    if let Some(migrate_fn) = &parsed.config.migrate_fn {
        let _ = writeln!(
            out,
            "    fn migrate(from_version: u32, raw_json: &::serde_json::Value) -> Result<Self::State, {cp}::DurableMachineError> {{"
        );
        let _ = writeln!(out, "        {migrate_fn}(from_version, raw_json)");
        let _ = writeln!(out, "    }}");
    }
    let ctx_ident = &parsed.ctx_ident;
    let _ = writeln!(
        out,
        "    fn step<'a>(&'a self, state: &'a mut Self::State, mut input: Option<{cp}::DurableInput>, {ctx_ident}: &'a mut {cp}::DurableMachineCtx<'_, Self::Deps>) -> {cp}::MachineFuture<'a, Result<{cp}::MachineStep<Self::Output>, Self::Error>> {{"
    );
    let _ = writeln!(out, "        Box::pin(async move {{");
    let _ = writeln!(out, "            loop {{");
    let _ = writeln!(out, "                match state.pc {{");
    for block in &compiler.blocks {
        let _ = writeln!(out, "                    {pc_enum}::{} => {{", block.pc);
        for var in &block.live_in {
            let _ = writeln!(
                out,
                "                        let Some(mut {var}) = state.vars.{var}.take() else {{ return Ok({cp}::MachineStep::BlockedByUnknown {{ step_id: String::from(\"{var}\"), reason: String::from(\"missing durable variable `{var}` in persisted state\") }}); }};"
            );
        }
        for line in block.code.lines() {
            let _ = writeln!(out, "                        {line}");
        }
        let _ = writeln!(out, "                    }}");
    }
    let _ = writeln!(out, "                    {pc_enum}::Done => {{");
    let _ = writeln!(
        out,
        "                        return Ok({cp}::MachineStep::BlockedByUnknown {{ step_id: String::from(\"done\"), reason: String::from(\"durable machine already completed\") }});"
    );
    let _ = writeln!(out, "                    }}");
    let _ = writeln!(out, "                }}");
    let _ = writeln!(out, "            }}");
    let _ = writeln!(out, "        }})");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");

    out.parse().map_err(|_| {
        (
            parsed.fn_span,
            "durable_flow! generated invalid Rust tokens (check expression syntax inside flow)",
        )
    })
}

fn parse_config_tokens(tokens: &[TokenTree], config: &mut FlowConfig) -> Result<(), Error> {
    let mut i = 0;
    while i < tokens.len() {
        let TokenTree::Ident(key) = &tokens[i] else {
            return Err((tokens[i].span(), "expected config key identifier"));
        };
        let key_str = key.to_string();
        let key_span = key.span();
        i += 1;
        if i >= tokens.len() || !is_punct(&tokens[i], '=') {
            return Err((key_span, "expected `=` after durable_flow config key"));
        }
        i += 1;
        let start = i;
        while i < tokens.len() && !is_punct(&tokens[i], ',') {
            i += 1;
        }
        let val_tokens = &tokens[start..i];
        if val_tokens.is_empty() {
            return Err((key_span, "expected value after `=`"));
        }
        match key_str.as_str() {
            "name" => {
                config.name = Some(parse_string_literal(&val_tokens[0])?);
            }
            "version" => {
                let raw = tokens_to_string(val_tokens);
                let parsed = raw
                    .trim()
                    .replace('_', "")
                    .parse::<u32>()
                    .map_err(|_| (key_span, "expected unsigned u32 integer for `version`"))?;
                config.version = Some(parsed);
            }
            "migrate" => {
                config.migrate_fn = Some(tokens_to_string(val_tokens));
            }
            "crate" => {
                config.crate_path = tokens_to_string(val_tokens);
            }
            "struct" | "machine" => {
                config.struct_name = Some(tokens_to_string(val_tokens).trim().to_owned());
            }
            _ => {
                return Err((
                    key_span,
                    "unknown durable_flow config key (expected name, version, migrate, struct, or crate)",
                ));
            }
        }
        if i < tokens.len() && is_punct(&tokens[i], ',') {
            i += 1;
        }
    }
    Ok(())
}

fn parse_fn_with_config(tokens: &[TokenTree], mut config: FlowConfig) -> Result<ParsedFn, Error> {
    let mut i = 0;
    // Skip outer attributes (and read #[durable_dialog(...)] if present inside durable_flow!).
    while i < tokens.len() && is_punct(&tokens[i], '#') {
        i += 1;
        if i < tokens.len()
            && let TokenTree::Group(g) = &tokens[i]
            && g.delimiter() == Delimiter::Bracket
        {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            if inner.len() == 2
                && is_ident(inner.first(), "durable_dialog")
                && let TokenTree::Group(arg_group) = &inner[1]
            {
                let arg_toks: Vec<TokenTree> = arg_group.stream().into_iter().collect();
                parse_config_tokens(&arg_toks, &mut config)?;
            }
            i += 1;
        }
    }

    // Visibility (`pub`, `pub(crate)`, etc.)
    let mut vis_tokens = Vec::new();
    if i < tokens.len() && is_ident(Some(&tokens[i]), "pub") {
        vis_tokens.push(tokens[i].clone());
        i += 1;
        if i < tokens.len()
            && let TokenTree::Group(g) = &tokens[i]
            && g.delimiter() == Delimiter::Parenthesis
        {
            vis_tokens.push(tokens[i].clone());
            i += 1;
        }
    }
    let vis = tokens_to_string(&vis_tokens);

    // Optional `async`
    if i < tokens.len() && is_ident(Some(&tokens[i]), "async") {
        i += 1;
    }

    // `fn`
    if i >= tokens.len() || !is_ident(Some(&tokens[i]), "fn") {
        return Err((
            Span::call_site(),
            "expected `fn` in durable_flow! / #[durable_dialog]",
        ));
    }
    i += 1;

    // Function name
    let (fn_name, fn_span) = match tokens.get(i) {
        Some(TokenTree::Ident(id)) => (id.to_string(), id.span()),
        _ => return Err((Span::call_site(), "expected function name after `fn`")),
    };
    i += 1;

    // Parameters `(ctx: &mut DurableMachineCtx<'_, Deps>)`
    let Some(TokenTree::Group(params_group)) = tokens.get(i) else {
        return Err((fn_span, "expected parameter list `(...)`"));
    };
    if params_group.delimiter() != Delimiter::Parenthesis {
        return Err((params_group.span(), "expected `(...)` parameter list"));
    }
    let (ctx_ident, deps_ty) = parse_ctx_param(params_group)?;
    i += 1;

    // Return type `-> Result<Output, Error>`
    if i + 1 >= tokens.len() || !is_punct(&tokens[i], '-') || !is_punct(&tokens[i + 1], '>') {
        return Err((fn_span, "expected `-> Result<Output, Error>` return type"));
    }
    i += 2;
    let ret_start = i;
    while i < tokens.len() {
        if let TokenTree::Group(g) = &tokens[i]
            && (g.delimiter() == Delimiter::Brace || g.delimiter() == Delimiter::Bracket)
        {
            break;
        }
        i += 1;
    }
    let (output_ty, error_ty) = parse_result_type(&tokens[ret_start..i], fn_span)?;

    // Optional `[name = "...", version = 1, ...]` config block before body
    if let Some(TokenTree::Group(cfg_group)) = tokens.get(i)
        && cfg_group.delimiter() == Delimiter::Bracket
    {
        let cfg_toks: Vec<TokenTree> = cfg_group.stream().into_iter().collect();
        parse_config_tokens(&cfg_toks, &mut config)?;
        i += 1;
    }

    // Body `{ ... }`
    let Some(TokenTree::Group(body_group)) = tokens.get(i) else {
        return Err((fn_span, "expected function body `{ ... }`"));
    };
    if body_group.delimiter() != Delimiter::Brace {
        return Err((body_group.span(), "expected `{ ... }` body"));
    }

    Ok(ParsedFn {
        vis,
        fn_name,
        fn_span,
        ctx_ident,
        deps_ty,
        output_ty,
        error_ty,
        config,
        body: body_group.stream().into_iter().collect(),
    })
}

fn parse_ctx_param(group: &Group) -> Result<(String, String), Error> {
    let toks: Vec<TokenTree> = group.stream().into_iter().collect();
    if toks.is_empty() {
        return Ok((String::from("ctx"), String::from("()")));
    }
    let mut i = 0;
    if is_ident(toks.get(i), "mut") {
        i += 1;
    }
    let ctx_ident = match toks.get(i) {
        Some(TokenTree::Ident(id)) => id.to_string(),
        _ => return Err((group.span(), "expected context parameter identifier")),
    };
    i += 1;
    if i >= toks.len() || !is_punct(&toks[i], ':') {
        return Err((group.span(), "expected `:` after context parameter name"));
    }
    let ty_str = tokens_to_string(&toks[i + 1..]);
    let deps_ty = extract_last_angle_arg(&ty_str).unwrap_or_else(|| String::from("()"));
    Ok((ctx_ident, deps_ty))
}

fn extract_last_angle_arg(ty: &str) -> Option<String> {
    let open = ty.find('<')?;
    let close = ty.rfind('>')?;
    if close <= open {
        return None;
    }
    let inner = &ty[open + 1..close];
    let parts = split_top_level_commas(inner);
    parts.last().map(|s| s.trim().to_owned())
}

fn parse_result_type(tokens: &[TokenTree], span: Span) -> Result<(String, String), Error> {
    let raw = tokens_to_string(tokens);
    let open = raw.find('<').ok_or((
        span,
        "durable_flow! return type must be `Result<Output, Error>`",
    ))?;
    let close = raw.rfind('>').ok_or((
        span,
        "durable_flow! return type must be `Result<Output, Error>`",
    ))?;
    let parts = split_top_level_commas(&raw[open + 1..close]);
    if parts.len() != 2 {
        return Err((
            span,
            "durable_flow! return type must be `Result<Output, Error>` with two type arguments",
        ));
    }
    Ok((parts[0].trim().to_owned(), parts[1].trim().to_owned()))
}

fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut angle = 0_usize;
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    for ch in s.chars() {
        match ch {
            '<' => {
                angle += 1;
                cur.push(ch);
            }
            '>' => {
                angle = angle.saturating_sub(1);
                cur.push(ch);
            }
            '(' => {
                paren += 1;
                cur.push(ch);
            }
            ')' => {
                paren = paren.saturating_sub(1);
                cur.push(ch);
            }
            '[' => {
                bracket += 1;
                cur.push(ch);
            }
            ']' => {
                bracket = bracket.saturating_sub(1);
                cur.push(ch);
            }
            ',' if angle == 0 && paren == 0 && bracket == 0 => {
                parts.push(take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

fn parse_stmt_list(tokens: &[TokenTree]) -> Result<Vec<Stmt>, Error> {
    let mut stmts = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if is_punct(&tokens[i], ';') {
            i += 1;
            continue;
        }
        if is_ident(Some(&tokens[i]), "if") {
            let (stmt, next) = parse_if_stmt(tokens, i)?;
            stmts.push(stmt);
            i = next;
            continue;
        }
        if is_ident(Some(&tokens[i]), "match") {
            let (stmt, next) = parse_match_stmt(tokens, i)?;
            stmts.push(stmt);
            i = next;
            continue;
        }
        if is_ident(Some(&tokens[i]), "while") {
            let (stmt, next) = parse_while_stmt(tokens, i)?;
            stmts.push(stmt);
            i = next;
            continue;
        }
        if is_ident(Some(&tokens[i]), "loop") {
            let (stmt, next) = parse_loop_stmt(tokens, i)?;
            stmts.push(stmt);
            i = next;
            continue;
        }
        if is_ident(Some(&tokens[i]), "break") {
            i += 1;
            if i < tokens.len() && is_punct(&tokens[i], ';') {
                i += 1;
            }
            stmts.push(Stmt::Break);
            continue;
        }
        if is_ident(Some(&tokens[i]), "continue") {
            i += 1;
            if i < tokens.len() && is_punct(&tokens[i], ';') {
                i += 1;
            }
            stmts.push(Stmt::Continue);
            continue;
        }
        if is_ident(Some(&tokens[i]), "return") {
            i += 1;
            let start = i;
            while i < tokens.len() && !is_punct(&tokens[i], ';') {
                i += 1;
            }
            let expr = tokens_to_string(&tokens[start..i]);
            if i < tokens.len() && is_punct(&tokens[i], ';') {
                i += 1;
            }
            stmts.push(Stmt::Return(expr));
            continue;
        }
        if is_ident(Some(&tokens[i]), "let") {
            let (stmt, next) = parse_let_stmt(tokens, i)?;
            stmts.push(stmt);
            i = next;
            continue;
        }

        // Check standalone suspension macro invocation: `wait_text!(...);`, `sleep!(...);`, etc.
        if let Some((call, next)) = try_parse_suspend_call(tokens, i)? {
            let mut next_idx = next;
            if next_idx < tokens.len() && is_punct(&tokens[next_idx], '?') {
                next_idx += 1;
            }
            if next_idx < tokens.len() && is_punct(&tokens[next_idx], ';') {
                next_idx += 1;
            }
            stmts.push(Stmt::Suspend(call));
            i = next_idx;
            continue;
        }

        // Ordinary statement up to `;` (or trailing return expression if final tokens).
        let start = i;
        while i < tokens.len() && !is_punct(&tokens[i], ';') {
            i += 1;
        }
        let slice = &tokens[start..i];
        let has_semi = i < tokens.len() && is_punct(&tokens[i], ';');
        if has_semi {
            i += 1;
            let mut raw = tokens_to_string(slice);
            raw.push(';');
            stmts.push(Stmt::Raw(raw));
        } else {
            stmts.push(Stmt::Return(tokens_to_string(slice)));
        }
    }
    Ok(stmts)
}

fn parse_let_stmt(tokens: &[TokenTree], start_idx: usize) -> Result<(Stmt, usize), Error> {
    let mut i = start_idx + 1; // skip `let`
    let stmt_start = start_idx;
    if i < tokens.len() && is_ident(Some(&tokens[i]), "mut") {
        i += 1;
    }
    let name = if let Some(TokenTree::Ident(id)) = tokens.get(i) {
        id.to_string()
    } else {
        // Pattern destructuring without type -> treat as block-local raw statement.
        let mut end = stmt_start;
        while end < tokens.len() && !is_punct(&tokens[end], ';') {
            end += 1;
        }
        let mut raw = tokens_to_string(&tokens[stmt_start..end]);
        raw.push(';');
        if end < tokens.len() {
            end += 1;
        }
        return Ok((Stmt::Raw(raw), end));
    };
    i += 1;
    // Untyped `let tmp = expr;` stays block-local unless RHS is a suspension call (which requires a type).
    if i >= tokens.len() || !is_punct(&tokens[i], ':') {
        let mut end = stmt_start;
        while end < tokens.len() && !is_punct(&tokens[end], ';') {
            end += 1;
        }
        let slice = &tokens[stmt_start..end];
        if let Some(eq_pos) = slice.iter().position(|t| is_punct(t, '='))
            && try_parse_suspend_call(slice, eq_pos + 1)?.is_some()
        {
            return Err((
                tokens[stmt_start].span(),
                "suspension binding requires an explicit type annotation: `let name: Type = wait_text!(...);`",
            ));
        }
        let mut raw = tokens_to_string(slice);
        raw.push(';');
        if end < tokens.len() {
            end += 1;
        }
        return Ok((Stmt::Raw(raw), end));
    }
    i += 1; // skip `:`
    let ty_start = i;
    while i < tokens.len() && !is_punct(&tokens[i], '=') {
        i += 1;
    }
    if i >= tokens.len() {
        return Err((tokens[stmt_start].span(), "expected `=` in `let` statement"));
    }
    let ty = tokens_to_string(&tokens[ty_start..i]);
    i += 1; // skip `=`

    if let Some((call, next)) = try_parse_suspend_call(tokens, i)? {
        let mut end = next;
        if end < tokens.len() && is_punct(&tokens[end], '?') {
            end += 1;
        }
        if end < tokens.len() && is_punct(&tokens[end], ';') {
            end += 1;
        }
        return Ok((Stmt::LetSuspend { name, ty, call }, end));
    }

    let expr_start = i;
    while i < tokens.len() && !is_punct(&tokens[i], ';') {
        i += 1;
    }
    let init = tokens_to_string(&tokens[expr_start..i]);
    if i < tokens.len() && is_punct(&tokens[i], ';') {
        i += 1;
    }
    Ok((Stmt::LetTyped { name, ty, init }, i))
}

fn parse_if_stmt(tokens: &[TokenTree], start_idx: usize) -> Result<(Stmt, usize), Error> {
    let mut i = start_idx + 1; // skip `if`
    let cond_start = i;
    while i < tokens.len() {
        if let TokenTree::Group(g) = &tokens[i]
            && g.delimiter() == Delimiter::Brace
        {
            break;
        }
        i += 1;
    }
    let Some(TokenTree::Group(then_group)) = tokens.get(i) else {
        return Err((
            tokens[start_idx].span(),
            "expected `{ ... }` after `if` condition",
        ));
    };
    let cond = tokens_to_string(&tokens[cond_start..i]);
    let then_body = parse_stmt_list(&then_group.stream().into_iter().collect::<Vec<_>>())?;
    i += 1;

    let mut else_body = Vec::new();
    if i < tokens.len() && is_ident(Some(&tokens[i]), "else") {
        i += 1;
        if i < tokens.len() && is_ident(Some(&tokens[i]), "if") {
            let (nested_if, next) = parse_if_stmt(tokens, i)?;
            else_body.push(nested_if);
            i = next;
        } else if let Some(TokenTree::Group(else_group)) = tokens.get(i)
            && else_group.delimiter() == Delimiter::Brace
        {
            else_body = parse_stmt_list(&else_group.stream().into_iter().collect::<Vec<_>>())?;
            i += 1;
        } else {
            return Err((
                tokens[start_idx].span(),
                "expected `{ ... }` or `if` after `else`",
            ));
        }
    }
    Ok((
        Stmt::If {
            cond,
            then_body,
            else_body,
        },
        i,
    ))
}

fn parse_while_stmt(tokens: &[TokenTree], start_idx: usize) -> Result<(Stmt, usize), Error> {
    let mut i = start_idx + 1; // skip `while`
    let cond_start = i;
    while i < tokens.len() {
        if let TokenTree::Group(g) = &tokens[i]
            && g.delimiter() == Delimiter::Brace
        {
            break;
        }
        i += 1;
    }
    let Some(TokenTree::Group(body_group)) = tokens.get(i) else {
        return Err((
            tokens[start_idx].span(),
            "expected `{ ... }` after `while` condition",
        ));
    };
    let cond = tokens_to_string(&tokens[cond_start..i]);
    let body = parse_stmt_list(&body_group.stream().into_iter().collect::<Vec<_>>())?;
    Ok((Stmt::While { cond, body }, i + 1))
}

fn parse_loop_stmt(tokens: &[TokenTree], start_idx: usize) -> Result<(Stmt, usize), Error> {
    let Some(TokenTree::Group(body_group)) = tokens.get(start_idx + 1) else {
        return Err((tokens[start_idx].span(), "expected `{ ... }` after `loop`"));
    };
    if body_group.delimiter() != Delimiter::Brace {
        return Err((body_group.span(), "expected `{ ... }` after `loop`"));
    }
    let body = parse_stmt_list(&body_group.stream().into_iter().collect::<Vec<_>>())?;
    Ok((Stmt::Loop { body }, start_idx + 2))
}

fn parse_match_stmt(tokens: &[TokenTree], start_idx: usize) -> Result<(Stmt, usize), Error> {
    let mut i = start_idx + 1; // skip `match`
    let scr_start = i;
    while i < tokens.len() {
        if let TokenTree::Group(g) = &tokens[i]
            && g.delimiter() == Delimiter::Brace
        {
            break;
        }
        i += 1;
    }
    let Some(TokenTree::Group(arms_group)) = tokens.get(i) else {
        return Err((tokens[start_idx].span(), "expected `{ ... }` match arms"));
    };
    let scrutinee = tokens_to_string(&tokens[scr_start..i]);
    let arm_tokens: Vec<TokenTree> = arms_group.stream().into_iter().collect();
    let mut arms = Vec::new();
    let mut j = 0;
    while j < arm_tokens.len() {
        let pat_start = j;
        while j + 1 < arm_tokens.len()
            && !(is_punct(&arm_tokens[j], '=') && is_punct(&arm_tokens[j + 1], '>'))
        {
            j += 1;
        }
        if j + 1 >= arm_tokens.len() {
            return Err((arms_group.span(), "expected `=>` in match arm"));
        }
        let pat = tokens_to_string(&arm_tokens[pat_start..j]);
        j += 2; // skip `=>`
        let arm_body = if let Some(TokenTree::Group(g)) = arm_tokens.get(j)
            && g.delimiter() == Delimiter::Brace
        {
            j += 1;
            if j < arm_tokens.len() && is_punct(&arm_tokens[j], ',') {
                j += 1;
            }
            parse_stmt_list(&g.stream().into_iter().collect::<Vec<_>>())?
        } else {
            let expr_start = j;
            while j < arm_tokens.len() && !is_punct(&arm_tokens[j], ',') {
                j += 1;
            }
            let arm_slice = &arm_tokens[expr_start..j];
            if j < arm_tokens.len() && is_punct(&arm_tokens[j], ',') {
                j += 1;
            }
            parse_stmt_list(arm_slice)?
        };
        arms.push((pat, arm_body));
    }
    Ok((Stmt::Match { scrutinee, arms }, i + 1))
}

#[expect(
    clippy::too_many_lines,
    reason = "parses all six suspension macro forms in one dispatch table"
)]
fn try_parse_suspend_call(
    tokens: &[TokenTree],
    idx: usize,
) -> Result<Option<(SuspendCall, usize)>, Error> {
    let Some(TokenTree::Ident(mac)) = tokens.get(idx) else {
        return Ok(None);
    };
    let mac_name = mac.to_string();
    if !matches!(
        mac_name.as_str(),
        "wait_text" | "wait_action" | "awakeable" | "try_awakeable" | "step" | "sleep"
    ) {
        return Ok(None);
    }
    if idx + 2 >= tokens.len() || !is_punct(&tokens[idx + 1], '!') {
        return Ok(None);
    }
    let TokenTree::Group(arg_group) = &tokens[idx + 2] else {
        return Err((mac.span(), "expected `(...)` after suspension macro `!`"));
    };
    let args = split_token_args(&arg_group.stream().into_iter().collect::<Vec<_>>());
    let call = match mac_name.as_str() {
        "wait_text" => {
            let mut prompt = None;
            let mut timeout_ms = None;
            for arg in &args {
                if let Some((k, v)) = parse_named_arg(arg)
                    && k == "timeout_ms"
                {
                    timeout_ms = Some(v);
                } else {
                    prompt = Some(tokens_to_string(arg));
                }
            }
            SuspendCall::WaitText { prompt, timeout_ms }
        }
        "wait_action" => {
            let mut prompt = None;
            let mut actions = Vec::new();
            let mut timeout_ms = None;
            for arg in &args {
                if let Some((k, v)) = parse_named_arg(arg)
                    && k == "timeout_ms"
                {
                    timeout_ms = Some(v);
                } else if arg.len() == 1
                    && let TokenTree::Group(g) = &arg[0]
                    && g.delimiter() == Delimiter::Bracket
                {
                    for item in split_token_args(&g.stream().into_iter().collect::<Vec<_>>()) {
                        actions.push(tokens_to_string(&item));
                    }
                } else {
                    prompt = Some(tokens_to_string(arg));
                }
            }
            SuspendCall::WaitAction {
                prompt,
                actions,
                timeout_ms,
            }
        }
        "awakeable" | "try_awakeable" => {
            let mut tag = None;
            let mut timeout_ms = None;
            for arg in &args {
                if let Some((k, v)) = parse_named_arg(arg)
                    && k == "timeout_ms"
                {
                    timeout_ms = Some(v);
                } else {
                    tag = Some(tokens_to_string(arg));
                }
            }
            let tag = tag.ok_or((mac.span(), "awakeable! requires a tag argument"))?;
            SuspendCall::Awakeable {
                tag,
                timeout_ms,
                fallible: mac_name == "try_awakeable",
            }
        }
        "step" => {
            if args.len() < 3 {
                return Err((
                    mac.span(),
                    "step! requires 3 arguments: `step!(\"id\", idempotent = true|false, { body })`",
                ));
            }
            let step_id = tokens_to_string(&args[0]);
            let idempotent = match parse_named_arg(&args[1]) {
                Some((k, v)) if k == "idempotent" => match v.trim() {
                    "true" => true,
                    "false" => false,
                    _ => return Err((mac.span(), "`idempotent` must be `true` or `false`")),
                },
                _ => {
                    return Err((
                        mac.span(),
                        "second argument of step! must be `idempotent = true` or `idempotent = false`",
                    ));
                }
            };
            let body = tokens_to_string(&args[2]);
            SuspendCall::Step {
                step_id,
                idempotent,
                body,
            }
        }
        "sleep" => {
            if args.len() != 1 {
                return Err((
                    mac.span(),
                    "sleep! requires exactly one duration_ms expression",
                ));
            }
            SuspendCall::Sleep {
                duration_ms: tokens_to_string(&args[0]),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some((call, idx + 3)))
}

fn split_token_args(tokens: &[TokenTree]) -> Vec<Vec<TokenTree>> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for tok in tokens {
        if is_punct(tok, ',') {
            if !cur.is_empty() {
                out.push(take(&mut cur));
            }
        } else {
            cur.push(tok.clone());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_named_arg(arg: &[TokenTree]) -> Option<(String, String)> {
    if arg.len() >= 3
        && let TokenTree::Ident(k) = &arg[0]
        && is_punct(&arg[1], '=')
    {
        return Some((k.to_string(), tokens_to_string(&arg[2..])));
    }
    None
}

fn is_punct(tok: &TokenTree, ch: char) -> bool {
    matches!(tok, TokenTree::Punct(p) if p.as_char() == ch)
}

fn tokens_to_string(tokens: &[TokenTree]) -> String {
    let mut out = String::new();
    let mut prev_joint = false;
    for (idx, tok) in tokens.iter().enumerate() {
        if idx > 0 && !prev_joint {
            out.push(' ');
        }
        match tok {
            TokenTree::Punct(p) => {
                out.push(p.as_char());
                prev_joint = p.spacing() == Spacing::Joint;
            }
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter() {
                    Delimiter::Parenthesis => ('(', ')'),
                    Delimiter::Bracket => ('[', ']'),
                    Delimiter::Brace => ('{', '}'),
                    Delimiter::None => (' ', ' '),
                };
                out.push(open);
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                out.push_str(&tokens_to_string(&inner));
                out.push(close);
                prev_joint = false;
            }
            TokenTree::Ident(id) => {
                out.push_str(&id.to_string());
                prev_joint = false;
            }
            TokenTree::Literal(lit) => {
                out.push_str(&lit.to_string());
                prev_joint = false;
            }
        }
    }
    out
}

fn to_pascal_case(snake: &str) -> String {
    let mut out = String::new();
    for part in snake.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            for up in first.to_uppercase() {
                out.push(up);
            }
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        String::from("DurableFlow")
    } else {
        out
    }
}

fn collect_used_idents_in_str(src: &str, out: &mut BTreeSet<String>) {
    let mut cur = String::new();
    for ch in src.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.insert(take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.insert(cur);
    }
}

fn collect_used_idents_in_call(call: &SuspendCall, out: &mut BTreeSet<String>) {
    match call {
        SuspendCall::WaitText { prompt, timeout_ms } => {
            if let Some(p) = prompt {
                collect_used_idents_in_str(p, out);
            }
            if let Some(t) = timeout_ms {
                collect_used_idents_in_str(t, out);
            }
        }
        SuspendCall::WaitAction {
            prompt,
            actions,
            timeout_ms,
        } => {
            if let Some(p) = prompt {
                collect_used_idents_in_str(p, out);
            }
            for a in actions {
                collect_used_idents_in_str(a, out);
            }
            if let Some(t) = timeout_ms {
                collect_used_idents_in_str(t, out);
            }
        }
        SuspendCall::Awakeable {
            tag, timeout_ms, ..
        } => {
            collect_used_idents_in_str(tag, out);
            if let Some(t) = timeout_ms {
                collect_used_idents_in_str(t, out);
            }
        }
        SuspendCall::Step { step_id, body, .. } => {
            collect_used_idents_in_str(step_id, out);
            collect_used_idents_in_str(body, out);
        }
        SuspendCall::Sleep { duration_ms } => {
            collect_used_idents_in_str(duration_ms, out);
        }
    }
}

fn collect_used_idents_in_stmts(stmts: &[Stmt], out: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::LetTyped { init, .. } | Stmt::Return(init) | Stmt::Raw(init) => {
                collect_used_idents_in_str(init, out);
            }
            Stmt::LetSuspend { call, .. } | Stmt::Suspend(call) => {
                collect_used_idents_in_call(call, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_used_idents_in_str(cond, out);
                collect_used_idents_in_stmts(then_body, out);
                collect_used_idents_in_stmts(else_body, out);
            }
            Stmt::Match { scrutinee, arms } => {
                collect_used_idents_in_str(scrutinee, out);
                for (pat, body) in arms {
                    collect_used_idents_in_str(pat, out);
                    collect_used_idents_in_stmts(body, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_used_idents_in_str(cond, out);
                collect_used_idents_in_stmts(body, out);
            }
            Stmt::Loop { body } => {
                collect_used_idents_in_stmts(body, out);
            }
            Stmt::Break | Stmt::Continue => {}
        }
    }
}
