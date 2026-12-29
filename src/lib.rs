//! L1: the equivalence table and macro expansion.
//!
//! The second layer of the pipeline in `docs/01-architecture.md`.  It owns the
//! eqtb, the save stack that makes groups work, and the expansion loop that
//! turns a token stream into a token stream.  It does not typeset, and it does
//! not execute: the interpreter above it asks for expanded tokens and dispatches
//! on them.
//!
//! The behaviour is specified in `spec/expand.allium`, `spec/interp.allium`,
//! `spec/registers.allium`, `spec/fonts.allium`, `spec/print.allium`,
//! `spec/codes.allium`, `spec/chardef.allium`, `spec/toks.allium`,
//! `spec/glue.allium`, `spec/arithmetic.allium`,
//! `spec/parameters.allium`, `spec/muglue.allium`,
//! `spec/tokspar.allium`, `spec/string.allium`, `spec/case.allium`,
//! `spec/noexpand.allium`, `spec/aftergroup.allium`,
//! `spec/afterassignment.allium`, `spec/active.allium`,
//! `spec/mathfonts.allium`, `spec/interaction.allium`,
//! `spec/curfont.allium`, `spec/pagedims.allium`, `spec/lists.allium`,
//! `spec/par.allium`, `spec/align.allium`, `spec/unbox.allium`,
//! `spec/showbox.allium`, `spec/format.allium`, `spec/ligature.allium` and
//! `spec/page.allium`.

pub mod diag;
pub mod eqtb;
pub mod expand;
mod image;
pub mod interp;
mod regex;
pub mod print;
pub mod show;

pub use diag::{Diagnostic, DiagnosticKind};
pub use eqtb::{
    Code, Eqtb, Font, FontMetrics, Interaction, Macro, MacroId, MathSize, Meaning, Primitive, Undo,
};
pub use expand::{has_file_extension, tex_file_name, DefKind, Expander, Value};
pub use interp::{
    BoxMove, ChunkDestination, FileSink, FileSource, FontSource, Interpreter, LuaChunk,
    LuaHostChanges, LuaHostSnapshot, LuaInput, LuaMacroBody, LuaOutput, LuaPushToken, LuaScanRequest,
    LuaWrittenNode, LuaTokenSnapshot,
    LuaScanValue, LuaScannedToken, LuaSource, Mode, Stop,
};
