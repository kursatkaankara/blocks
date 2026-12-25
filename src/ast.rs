use crate::lexer::Comment;
use crate::span::Span;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Program {
    pub module_name: Option<String>,
    pub imports: Vec<ImportDecl>,
    pub items: Vec<Item>,
    /// Comments before the first item / after the last item (kept only for formatting).
    pub header_comments: Vec<Comment>,
    pub footer_comments: Vec<Comment>,
    /// Display paths indexed by `Span::file` (empty for in-memory sources).
    pub files: Vec<String>,
    /// Every type written by name, and where (for repairs; `TypeExpr` itself has no spans).
    pub type_refs: Vec<(String, Span)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportDecl {
    pub path: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Const(ConstDecl),
    Type(TypeDecl),
    Enum(EnumDecl),
    Fn(FnDecl),
    Test(TestDecl),
}

impl Item {
    /// Comments written directly above the block.
    pub fn leading_comments_mut(&mut self) -> &mut Vec<Comment> {
        match self {
            Item::Const(c) => &mut c.comments,
            Item::Type(t) => &mut t.comments,
            Item::Enum(e) => &mut e.comments,
            Item::Fn(f) => &mut f.comments,
            Item::Test(t) => &mut t.comments,
        }
    }

    pub fn leading_comments(&self) -> &[Comment] {
        match self {
            Item::Const(c) => &c.comments,
            Item::Type(t) => &t.comments,
            Item::Enum(e) => &e.comments,
            Item::Fn(f) => &f.comments,
            Item::Test(t) => &t.comments,
        }
    }

    /// Deterministic semantic Block ID used by AI agents (`fn:name`, `type:Name`, `enum:Name`, `const:NAME`, `test:name`).
    pub fn block_id(&self) -> String {
        match self {
            Item::Const(c) => format!("const:{}", c.name),
            Item::Type(t) => format!("type:{}", t.name),
            Item::Enum(e) => format!("enum:{}", e.name),
            Item::Fn(f) => format!("fn:{}", f.name),
            Item::Test(t) => format!("test:{}", t.name),
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Item::Const(_) => "const",
            Item::Type(_) => "type",
            Item::Enum(_) => "enum",
            Item::Fn(_) => "fn",
            Item::Test(_) => "test",
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Item::Const(c) => &c.name,
            Item::Type(t) => &t.name,
            Item::Enum(e) => &e.name,
            Item::Fn(f) => &f.name,
            Item::Test(t) => &t.name,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Item::Const(c) => c.span,
            Item::Type(t) => t.span,
            Item::Enum(e) => e.span,
            Item::Fn(f) => f.span,
            Item::Test(t) => t.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl {
    pub name: String,
    pub intent: Option<String>,
    pub fields: Vec<FieldDecl>,
    /// Conditions over the fields that hold for every value of the type.
    pub invariants: Vec<EnsureClause>,
    pub comments: Vec<Comment>,
    pub tail_comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub name: String,
    pub intent: Option<String>,
    pub variants: Vec<VariantDecl>,
    pub comments: Vec<Comment>,
    pub tail_comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    Io,
    FsRead,
    FsWrite,
    Env,
    Time,
    Rand,
    Net,
}

impl Capability {
    pub const ALL: [Capability; 7] = [
        Capability::Io,
        Capability::FsRead,
        Capability::FsWrite,
        Capability::Env,
        Capability::Time,
        Capability::Rand,
        Capability::Net,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Capability::Io => "io",
            Capability::FsRead => "fs.read",
            Capability::FsWrite => "fs.write",
            Capability::Env => "env",
            Capability::Time => "time",
            Capability::Rand => "rand",
            Capability::Net => "net",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "io" => Some(Capability::Io),
            "fs.read" => Some(Capability::FsRead),
            "fs.write" => Some(Capability::FsWrite),
            "env" => Some(Capability::Env),
            "time" => Some(Capability::Time),
            "rand" => Some(Capability::Rand),
            "net" => Some(Capability::Net),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: String,
    /// `fn first[T](...)`: names standing for any type.
    pub type_params: Vec<String>,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub capabilities: Vec<Capability>,
    pub intent: Option<String>,
    pub requires: Vec<RequireClause>,
    pub ensures: Vec<EnsureClause>,
    pub body: Vec<Stmt>,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub is_inout: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequireClause {
    pub cond: Expr,
    pub else_err: Option<Expr>,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnsureClause {
    pub cond: Expr,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestDecl {
    pub name: String,
    /// `test "..." for xs: List[Int]`: the body must hold for every value of these types.
    pub params: Vec<Param>,
    /// Generated values that break one of these are skipped.
    pub requires: Vec<RequireClause>,
    pub body: Vec<Stmt>,
    pub comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    Unit,
    Named(String),
    List(Box<TypeExpr>),
    Map(Box<TypeExpr>, Box<TypeExpr>),
    Option(Box<TypeExpr>),
    Result(Box<TypeExpr>, Box<TypeExpr>),
}

impl TypeExpr {
    pub fn display(&self) -> String {
        match self {
            TypeExpr::Unit => "Unit".to_string(),
            TypeExpr::Named(n) => n.clone(),
            TypeExpr::List(inner) => format!("List[{}]", inner.display()),
            TypeExpr::Map(k, v) => format!("Map[{}, {}]", k.display(), v.display()),
            TypeExpr::Option(inner) => match inner.as_ref() {
                TypeExpr::Result(_, _) => format!("({})?", inner.display()),
                _ => format!("{}?", inner.display()),
            },
            TypeExpr::Result(ok, err) => {
                let ok_s = match ok.as_ref() {
                    TypeExpr::Result(_, _) => format!("({})", ok.display()),
                    _ => ok.display(),
                };
                let err_s = match err.as_ref() {
                    TypeExpr::Result(_, _) | TypeExpr::Option(_) => format!("({})", err.display()),
                    _ => err.display(),
                };
                format!("{ok_s} ! {err_s}")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
}

impl AssignOp {
    pub fn as_str(self) -> &'static str {
        match self {
            AssignOp::Assign => "=",
            AssignOp::AddAssign => "+=",
            AssignOp::SubAssign => "-=",
            AssignOp::MulAssign => "*=",
            AssignOp::DivAssign => "/=",
            AssignOp::ModAssign => "%=",
        }
    }

    /// The arithmetic operator of a compound assignment (`None` for plain `=`).
    pub fn bin_op(self) -> Option<BinOp> {
        match self {
            AssignOp::Assign => None,
            AssignOp::AddAssign => Some(BinOp::Add),
            AssignOp::SubAssign => Some(BinOp::Sub),
            AssignOp::MulAssign => Some(BinOp::Mul),
            AssignOp::DivAssign => Some(BinOp::Div),
            AssignOp::ModAssign => Some(BinOp::Mod),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let {
        name: String,
        ty: Option<TypeExpr>,
        value: Expr,
        is_mut: bool,
        span: Span,
    },
    Assign {
        /// A *place*: a mutable variable followed by any chain of `.field` / `[index]`.
        target: Expr,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    ForRange {
        var: String,
        start: Expr,
        end: Expr,
        inclusive: bool,
        body: Vec<Stmt>,
        span: Span,
    },
    ForIn {
        var: String,
        iter: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Assert {
        cond: Expr,
        message: Option<Expr>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Expr(Expr),
    /// Formatting trivia; stripped before checking and execution.
    Comment(Comment),
}

impl Stmt {
    pub fn span(&self) -> Span {
        match self {
            Stmt::Let { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::If { span, .. }
            | Stmt::While { span, .. }
            | Stmt::ForRange { span, .. }
            | Stmt::ForIn { span, .. }
            | Stmt::Return { span, .. }
            | Stmt::Assert { span, .. } => *span,
            Stmt::Break(s) | Stmt::Continue(s) => *s,
            Stmt::Expr(e) => e.span,
            Stmt::Comment(c) => c.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }

    /// Root variable of a place expression (`a`, `a.b`, `a.b[i].c` -> `a`).
    pub fn place_root(&self) -> Option<&str> {
        match &self.kind {
            ExprKind::Ident(n) => Some(n),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => base.place_root(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum InterpPart {
    Literal(String),
    Expr(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl BinOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallArg {
    /// `f(name: value)`; must match the parameter at this position.
    pub name: Option<String>,
    pub is_inout: bool,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PipeStage {
    Filter {
        param: String,
        body: Box<Expr>,
    },
    Map {
        param: String,
        body: Box<Expr>,
    },
    Fold {
        init: Box<Expr>,
        acc_param: String,
        item_param: String,
        body: Box<Expr>,
    },
    Any {
        param: String,
        body: Box<Expr>,
    },
    All {
        param: String,
        body: Box<Expr>,
    },
    Find {
        param: String,
        body: Box<Expr>,
    },
    /// Stable ascending sort by a key: `xs |> sort_by(|x| x.score)`.
    SortBy {
        param: String,
        body: Box<Expr>,
    },
    Call {
        callee: String,
        extra_args: Vec<CallArg>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    /// `case pattern if guard => ...`
    pub guard: Option<Expr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    Bind(String, Span),
    IntLit(i64, Span),
    BoolLit(bool, Span),
    StrLit(String, Span),
    NoneLit(Span),
    Some(Box<Pattern>, Span),
    Ok(Box<Pattern>, Span),
    Err(Box<Pattern>, Span),
    EnumVariant {
        enum_name: String,
        variant: String,
        args: Vec<Pattern>,
        span: Span,
    },
    /// `a | b`: alternatives without variables.
    Or(Vec<Pattern>, Span),
}

impl Pattern {
    pub fn span(&self) -> Span {
        match self {
            Pattern::Wildcard(s)
            | Pattern::Bind(_, s)
            | Pattern::IntLit(_, s)
            | Pattern::BoolLit(_, s)
            | Pattern::StrLit(_, s)
            | Pattern::NoneLit(s)
            | Pattern::Some(_, s)
            | Pattern::Ok(_, s)
            | Pattern::Err(_, s)
            | Pattern::Or(_, s)
            | Pattern::EnumVariant { span: s, .. } => *s,
        }
    }

    pub fn children(&self) -> &[Pattern] {
        match self {
            Pattern::Some(p, _) | Pattern::Ok(p, _) | Pattern::Err(p, _) => std::slice::from_ref(p),
            Pattern::EnumVariant { args: ps, .. } | Pattern::Or(ps, _) => ps,
            _ => &[],
        }
    }

    /// Calls `f` on this pattern and everything nested in it.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Pattern)) {
        f(self);
        self.children().iter().for_each(|p| p.walk(f));
    }

    /// Matches every value (whether or not it names it).
    pub fn is_catch_all(&self) -> bool {
        matches!(self, Pattern::Wildcard(_) | Pattern::Bind(_, _))
    }

    /// One constructor or literal deep: maps directly to a pattern of the native backend.
    pub fn is_flat(&self) -> bool {
        !matches!(self, Pattern::Or(_, _)) && self.children().iter().all(Pattern::is_catch_all)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    UnitLit,
    IntLit(i64),
    FloatLit(f64),
    BoolLit(bool),
    StrLit(String),
    InterpStr(Vec<InterpPart>),
    NoneLit,
    Ident(String),
    ListLit(Vec<Expr>),
    MapLit(Vec<(Expr, Expr)>),
    OkWrap(Box<Expr>),
    ErrWrap(Box<Expr>),
    SomeWrap(Box<Expr>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Try(Box<Expr>),
    Field {
        base: Box<Expr>,
        field: String,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    StructInit {
        type_name: String,
        fields: Vec<(String, Expr)>,
    },
    WithUpdate {
        base: Box<Expr>,
        updates: Vec<(String, Expr)>,
    },
    EnumInit {
        enum_name: String,
        variant: String,
        args: Vec<(Option<String>, Expr)>,
    },
    Call {
        callee: String,
        args: Vec<CallArg>,
    },
    IfExpr {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Pipe {
        lhs: Box<Expr>,
        stage: PipeStage,
    },
}

// ---- Generic traversal ----

/// Calls `f` on every expression in `expr` (pre-order), including lambda bodies and match arms.
pub fn walk_expr<'a>(expr: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    f(expr);
    match &expr.kind {
        ExprKind::UnitLit
        | ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StrLit(_)
        | ExprKind::NoneLit
        | ExprKind::Ident(_) => {}
        ExprKind::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    walk_expr(e, f);
                }
            }
        }
        ExprKind::ListLit(es) => es.iter().for_each(|e| walk_expr(e, f)),
        ExprKind::MapLit(kvs) => {
            for (k, v) in kvs {
                walk_expr(k, f);
                walk_expr(v, f);
            }
        }
        ExprKind::OkWrap(e)
        | ExprKind::ErrWrap(e)
        | ExprKind::SomeWrap(e)
        | ExprKind::Unary { expr: e, .. }
        | ExprKind::Try(e)
        | ExprKind::Field { base: e, .. } => walk_expr(e, f),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Index { base: lhs, index: rhs } => {
            walk_expr(lhs, f);
            walk_expr(rhs, f);
        }
        ExprKind::StructInit { fields, .. } => fields.iter().for_each(|(_, e)| walk_expr(e, f)),
        ExprKind::WithUpdate { base, updates } => {
            walk_expr(base, f);
            updates.iter().for_each(|(_, e)| walk_expr(e, f));
        }
        ExprKind::EnumInit { args, .. } => args.iter().for_each(|(_, e)| walk_expr(e, f)),
        ExprKind::Call { args, .. } => args.iter().for_each(|a| walk_expr(&a.expr, f)),
        ExprKind::IfExpr {
            cond,
            then_expr,
            else_expr,
        } => {
            walk_expr(cond, f);
            walk_expr(then_expr, f);
            walk_expr(else_expr, f);
        }
        ExprKind::Match { scrutinee, arms } => {
            walk_expr(scrutinee, f);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    walk_expr(g, f);
                }
                walk_stmts(&arm.body, f);
            }
        }
        ExprKind::Pipe { lhs, stage } => {
            walk_expr(lhs, f);
            match stage {
                PipeStage::Fold { init, body, .. } => {
                    walk_expr(init, f);
                    walk_expr(body, f);
                }
                PipeStage::Filter { body, .. }
                | PipeStage::Map { body, .. }
                | PipeStage::Any { body, .. }
                | PipeStage::All { body, .. }
                | PipeStage::Find { body, .. }
                | PipeStage::SortBy { body, .. } => walk_expr(body, f),
                PipeStage::Call { extra_args, .. } => {
                    extra_args.iter().for_each(|a| walk_expr(&a.expr, f))
                }
            }
        }
    }
}

/// Calls `f` on every expression inside a statement list (pre-order).
pub fn walk_stmts<'a>(stmts: &'a [Stmt], f: &mut dyn FnMut(&'a Expr)) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } => walk_expr(value, f),
            Stmt::Assign { target, value, .. } => {
                walk_expr(target, f);
                walk_expr(value, f);
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (c, b) in branches {
                    walk_expr(c, f);
                    walk_stmts(b, f);
                }
                if let Some(eb) = else_body {
                    walk_stmts(eb, f);
                }
            }
            Stmt::While { cond, body, .. } => {
                walk_expr(cond, f);
                walk_stmts(body, f);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                walk_expr(start, f);
                walk_expr(end, f);
                walk_stmts(body, f);
            }
            Stmt::ForIn { iter, body, .. } => {
                walk_expr(iter, f);
                walk_stmts(body, f);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    walk_expr(v, f);
                }
            }
            Stmt::Assert { cond, message, .. } => {
                walk_expr(cond, f);
                if let Some(m) = message {
                    walk_expr(m, f);
                }
            }
            Stmt::Expr(e) => walk_expr(e, f),
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::Comment(_) => {}
        }
    }
}

/// Calls `f` on every statement in the list, including statements nested in blocks and match arms.
pub fn walk_nested_stmts<'a>(stmts: &'a [Stmt], f: &mut dyn FnMut(&'a Stmt)) {
    fn arms_of<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Stmt)) {
        let mut bodies: Vec<&'a [Stmt]> = Vec::new();
        collect_arm_bodies(e, &mut bodies);
        for b in bodies {
            walk_nested_stmts(b, f);
        }
    }
    for s in stmts {
        f(s);
        match s {
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (c, b) in branches {
                    arms_of(c, f);
                    walk_nested_stmts(b, f);
                }
                if let Some(eb) = else_body {
                    walk_nested_stmts(eb, f);
                }
            }
            Stmt::While { cond, body, .. } => {
                arms_of(cond, f);
                walk_nested_stmts(body, f);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                arms_of(start, f);
                arms_of(end, f);
                walk_nested_stmts(body, f);
            }
            Stmt::ForIn { iter, body, .. } => {
                arms_of(iter, f);
                walk_nested_stmts(body, f);
            }
            Stmt::Let { value, .. } => arms_of(value, f),
            Stmt::Assign { target, value, .. } => {
                arms_of(target, f);
                arms_of(value, f);
            }
            Stmt::Return { value: Some(e), .. } | Stmt::Expr(e) => arms_of(e, f),
            Stmt::Assert { cond, message, .. } => {
                arms_of(cond, f);
                if let Some(m) = message {
                    arms_of(m, f);
                }
            }
            Stmt::Return { value: None, .. }
            | Stmt::Break(_)
            | Stmt::Continue(_)
            | Stmt::Comment(_) => {}
        }
    }
}

/// Outermost match-arm bodies inside `e` (nested ones are reached by recursing into each body).
pub(crate) fn collect_arm_bodies<'a>(e: &'a Expr, out: &mut Vec<&'a [Stmt]>) {
    // `walk_expr` also descends into arm bodies, so drop any match nested inside a collected one.
    let mut found: Vec<(Span, &'a [Stmt])> = Vec::new();
    walk_expr(e, &mut |x| {
        if let ExprKind::Match { arms, .. } = &x.kind {
            for arm in arms {
                found.push((arm.span, &arm.body));
            }
        }
    });
    for (i, (sp, body)) in found.iter().enumerate() {
        let nested = found.iter().enumerate().any(|(j, (o, _))| {
            i != j && o.start <= sp.start && sp.end <= o.end && (o.start, o.end) != (sp.start, sp.end)
        });
        if !nested {
            out.push(body);
        }
    }
}

/// Does this code assign to `name` (or any place inside it) or pass it `inout`?
pub fn mutates_var(stmts: &[Stmt], name: &str) -> bool {
    let mut hit = false;
    walk_nested_stmts(stmts, &mut |s| {
        if let Stmt::Assign { target, .. } = s {
            hit |= target.place_root() == Some(name);
        }
    });
    walk_stmts(stmts, &mut |e| hit |= passes_inout(e, name));
    hit
}

pub fn expr_mutates_var(expr: &Expr, name: &str) -> bool {
    let mut bodies = Vec::new();
    collect_arm_bodies(expr, &mut bodies);
    let mut hit = bodies.iter().any(|b| mutates_var(b, name));
    walk_expr(expr, &mut |e| hit |= passes_inout(e, name));
    hit
}

fn passes_inout(e: &Expr, name: &str) -> bool {
    let args = match &e.kind {
        ExprKind::Call { args, .. } => args,
        ExprKind::Pipe {
            stage: PipeStage::Call { extra_args, .. },
            ..
        } => extra_args,
        _ => return false,
    };
    args.iter()
        .any(|a| a.is_inout && a.expr.place_root() == Some(name))
}

/// Drops comment statements so that "last statement" always means the last *executable* statement.
pub fn strip_comments(prog: &mut Program) {
    prog.header_comments.clear();
    prog.footer_comments.clear();
    for item in &mut prog.items {
        strip_item_comments(item);
    }
}

pub fn strip_item_comments(item: &mut Item) {
    item.leading_comments_mut().clear();
    match item {
        Item::Const(c) => strip_expr(&mut c.value),
        Item::Type(t) => {
            t.tail_comments.clear();
            t.fields.iter_mut().for_each(|f| f.comments.clear());
            t.invariants.iter_mut().for_each(|i| i.comments.clear());
        }
        Item::Enum(e) => {
            e.tail_comments.clear();
            e.variants.iter_mut().for_each(|v| v.comments.clear());
        }
        Item::Fn(f) => {
            f.requires.iter_mut().for_each(|r| r.comments.clear());
            f.ensures.iter_mut().for_each(|r| r.comments.clear());
            strip_stmts(&mut f.body);
        }
        Item::Test(t) => {
            t.requires.iter_mut().for_each(|r| r.comments.clear());
            strip_stmts(&mut t.body);
        }
    }
}

/// Drops comments in statements, including those in `match` arms nested in an expression.
fn strip_stmts(stmts: &mut Vec<Stmt>) {
    edit_stmts(stmts, &mut |n| {
        if let Node::Stmts(ss) = n {
            ss.retain(|s| !matches!(s, Stmt::Comment(_)));
        }
    });
}

fn strip_expr(e: &mut Expr) {
    edit_expr(e, &mut |n| {
        if let Node::Stmts(ss) = n {
            ss.retain(|s| !matches!(s, Stmt::Comment(_)));
        }
    });
}

/// What `edit_stmts` hands out.
pub enum Node<'n> {
    Stmts(&'n mut Vec<Stmt>),
    Expr(&'n mut Expr),
}

/// Calls `f` on every statement list and expression, outermost first, before descending into it.
pub fn edit_stmts(stmts: &mut Vec<Stmt>, f: &mut dyn FnMut(Node)) {
    f(Node::Stmts(stmts));
    for s in stmts {
        match s {
            Stmt::Let { value, .. } => edit_expr(value, f),
            Stmt::Assign { target, value, .. } => {
                edit_expr(target, f);
                edit_expr(value, f);
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (c, b) in branches {
                    edit_expr(c, f);
                    edit_stmts(b, f);
                }
                if let Some(eb) = else_body {
                    edit_stmts(eb, f);
                }
            }
            Stmt::While { cond, body, .. } => {
                edit_expr(cond, f);
                edit_stmts(body, f);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                edit_expr(start, f);
                edit_expr(end, f);
                edit_stmts(body, f);
            }
            Stmt::ForIn { iter, body, .. } => {
                edit_expr(iter, f);
                edit_stmts(body, f);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    edit_expr(v, f);
                }
            }
            Stmt::Assert { cond, message, .. } => {
                edit_expr(cond, f);
                if let Some(m) = message {
                    edit_expr(m, f);
                }
            }
            Stmt::Expr(e) => edit_expr(e, f),
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::Comment(_) => {}
        }
    }
}

pub fn edit_expr(e: &mut Expr, f: &mut dyn FnMut(Node)) {
    f(Node::Expr(e));
    match &mut e.kind {
        ExprKind::UnitLit
        | ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StrLit(_)
        | ExprKind::NoneLit
        | ExprKind::Ident(_) => {}
        ExprKind::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    edit_expr(x, f);
                }
            }
        }
        ExprKind::ListLit(es) => es.iter_mut().for_each(|x| edit_expr(x, f)),
        ExprKind::MapLit(kvs) => {
            for (k, v) in kvs {
                edit_expr(k, f);
                edit_expr(v, f);
            }
        }
        ExprKind::OkWrap(x)
        | ExprKind::ErrWrap(x)
        | ExprKind::SomeWrap(x)
        | ExprKind::Unary { expr: x, .. }
        | ExprKind::Try(x)
        | ExprKind::Field { base: x, .. } => edit_expr(x, f),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Index { base: lhs, index: rhs } => {
            edit_expr(lhs, f);
            edit_expr(rhs, f);
        }
        ExprKind::StructInit { fields, .. } => fields.iter_mut().for_each(|(_, x)| edit_expr(x, f)),
        ExprKind::WithUpdate { base, updates } => {
            edit_expr(base, f);
            updates.iter_mut().for_each(|(_, x)| edit_expr(x, f));
        }
        ExprKind::EnumInit { args, .. } => args.iter_mut().for_each(|(_, x)| edit_expr(x, f)),
        ExprKind::Call { args, .. } => args.iter_mut().for_each(|a| edit_expr(&mut a.expr, f)),
        ExprKind::IfExpr {
            cond,
            then_expr,
            else_expr,
        } => {
            edit_expr(cond, f);
            edit_expr(then_expr, f);
            edit_expr(else_expr, f);
        }
        ExprKind::Match { scrutinee, arms } => {
            edit_expr(scrutinee, f);
            for a in arms {
                if let Some(g) = &mut a.guard {
                    edit_expr(g, f);
                }
                edit_stmts(&mut a.body, f);
            }
        }
        ExprKind::Pipe { lhs, stage } => {
            edit_expr(lhs, f);
            match stage {
                PipeStage::Fold { init, body, .. } => {
                    edit_expr(init, f);
                    edit_expr(body, f);
                }
                PipeStage::Filter { body, .. }
                | PipeStage::Map { body, .. }
                | PipeStage::Any { body, .. }
                | PipeStage::All { body, .. }
                | PipeStage::Find { body, .. }
                | PipeStage::SortBy { body, .. } => edit_expr(body, f),
                PipeStage::Call { extra_args, .. } => {
                    extra_args.iter_mut().for_each(|a| edit_expr(&mut a.expr, f))
                }
            }
        }
    }
}
