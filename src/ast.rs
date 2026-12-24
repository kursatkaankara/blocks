use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub module_name: Option<String>,
    pub imports: Vec<ImportDecl>,
    pub items: Vec<Item>,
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
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl {
    pub name: String,
    pub intent: Option<String>,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub name: String,
    pub intent: Option<String>,
    pub variants: Vec<VariantDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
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
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub capabilities: Vec<Capability>,
    pub intent: Option<String>,
    pub requires: Vec<RequireClause>,
    pub ensures: Vec<EnsureClause>,
    pub body: Vec<Stmt>,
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
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnsureClause {
    pub cond: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestDecl {
    pub name: String,
    pub body: Vec<Stmt>,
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
            TypeExpr::Result(ok, err) => format!("{} ! {}", ok.display(), err.display()),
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
}

impl AssignOp {
    pub fn as_str(self) -> &'static str {
        match self {
            AssignOp::Assign => "=",
            AssignOp::AddAssign => "+=",
            AssignOp::SubAssign => "-=",
            AssignOp::MulAssign => "*=",
            AssignOp::DivAssign => "/=",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AssignTarget {
    Var(String),
    Field { base: String, field: String },
    Index { base: String, index: Expr },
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
        target: AssignTarget,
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
    Call {
        callee: String,
        extra_args: Vec<CallArg>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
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
    Some(String, Span),
    Ok(String, Span),
    Err(String, Span),
    EnumVariant {
        enum_name: String,
        variant: String,
        bindings: Vec<String>,
        span: Span,
    },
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
            | Pattern::EnumVariant { span: s, .. } => *s,
        }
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
