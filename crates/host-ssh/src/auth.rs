//! 认证（RFC 4252），只做 `publickey` 方法。
//!
//! ## 报文序列
//!
//! ```text
//! client → USERAUTH_REQUEST(50)  method="publickey" has_sig=FALSE
//! server → USERAUTH_PK_OK(60)
//! client → USERAUTH_REQUEST(50)  method="publickey" has_sig=TRUE + signature
//! server → USERAUTH_SUCCESS(52) 或 FAILURE(51)
//! ```
//!
//! ## 签名的内容（RFC 4252 §7）—— **字段顺序不能错**
//!
//! ```text
//! string    session identifier
//! byte      SSH_MSG_USERAUTH_REQUEST (50)
//! string    user name
//! string    service name
//! string    "publickey"
//! boolean   TRUE
//! string    public key algorithm name
//! string    public key blob
//! ```

use ed25519_dalek::{Signature, Verifier, VerifyingKey};

/// 报文号。
pub const MSG_USERAUTH_REQUEST: u8 = 50;
/// 认证失败。
pub const MSG_USERAUTH_FAILURE: u8 = 51;
/// 认证成功。
pub const MSG_USERAUTH_SUCCESS: u8 = 52;
/// 公钥可用（服务端告诉客户端「这把钥匙我认，请签名」）。
pub const MSG_USERAUTH_PK_OK: u8 = 60;

/// 本片唯一支持的认证方法名。
pub const METHOD_PUBLICKEY: &[u8] = b"publickey";
/// 公钥算法名（RFC 8709）。
pub const ALG_ED25519: &[u8] = b"ssh-ed25519";

/// 验签失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// 公钥 blob 形状不对（应该是 `string "ssh-ed25519" || string key`）。
    BadKeyBlob,
    /// 公钥不是合法的 Ed25519 点（含弱公钥）。
    BadKey,
    /// 签名不是 64 字节。
    BadSignature,
    /// **验签失败**。
    VerifyFailed,
    /// 输出缓冲不够。
    NoSpace,
}

/// 从 SSH 公钥 blob 解出 Ed25519 公钥。
///
/// blob 形状：`string "ssh-ed25519"` 后跟 `string key(32 字节)`。
pub fn parse_ed25519_blob(blob: &[u8]) -> Result<VerifyingKey, AuthError> {
    // 第一个 string：算法名
    if blob.len() < 4 {
        return Err(AuthError::BadKeyBlob);
    }
    let n = u32::from_be_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    if 4 + n > blob.len() || &blob[4..4 + n] != ALG_ED25519 {
        return Err(AuthError::BadKeyBlob);
    }
    let rest = &blob[4 + n..];
    if rest.len() < 4 {
        return Err(AuthError::BadKeyBlob);
    }
    let m = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
    if m != 32 || 4 + m > rest.len() {
        return Err(AuthError::BadKeyBlob);
    }
    let mut kb = [0u8; 32];
    kb.copy_from_slice(&rest[4..4 + m]);
    // **`VerifyingKey::from_bytes` 会拒绝弱公钥**（非规范编码、小阶点）。
    VerifyingKey::from_bytes(&kb).map_err(|_| AuthError::BadKey)
}

/// 拼出 RFC 4252 §7 的「被签名数据」。
///
/// **字段顺序与类型都不能错** —— 少一个或换一个顺序，真签名也会验不过。
/// 返回写入的字节数。
pub fn build_signed_data(
    out: &mut [u8],
    session_id: &[u8],
    user: &[u8],
    service: &[u8],
    pubkey_blob: &[u8],
) -> Result<usize, AuthError> {
    let mut at = 0usize;
    // 每个 string = 4 字节长度 + 内容。
    let need = 4 + session_id.len()
        + 1
        + 4 + user.len()
        + 4 + service.len()
        + 4 + METHOD_PUBLICKEY.len()
        + 1
        + 4 + ALG_ED25519.len()
        + 4 + pubkey_blob.len();
    if out.len() < need {
        return Err(AuthError::NoSpace);
    }
    // 用独立函数而不是闭包：闭包会长期借用 `out`，与后面的直接写入冲突
    // （实测 E0503/E0506）。
    fn put_str(out: &mut [u8], at: &mut usize, s: &[u8]) {
        out[*at..*at + 4].copy_from_slice(&(s.len() as u32).to_be_bytes());
        out[*at + 4..*at + 4 + s.len()].copy_from_slice(s);
        *at += 4 + s.len();
    }
    put_str(out, &mut at, session_id);
    out[at] = MSG_USERAUTH_REQUEST;
    at += 1;
    put_str(out, &mut at, user);
    put_str(out, &mut at, service);
    put_str(out, &mut at, METHOD_PUBLICKEY);
    out[at] = 1; // boolean TRUE
    at += 1;
    put_str(out, &mut at, ALG_ED25519);
    put_str(out, &mut at, pubkey_blob);
    Ok(at)
}

/// 验证一个公钥认证签名。
///
/// `sig` 是 SSH 的 `string` 里那 64 字节（本函数不做外层 `string` 解包）。
pub fn verify_publickey(
    pubkey_blob: &[u8],
    session_id: &[u8],
    user: &[u8],
    service: &[u8],
    sig: &[u8],
) -> Result<(), AuthError> {
    let vk = parse_ed25519_blob(pubkey_blob)?;
    if sig.len() != 64 {
        return Err(AuthError::BadSignature);
    }
    let mut sb = [0u8; 64];
    sb.copy_from_slice(sig);
    let signature = Signature::from_bytes(&sb);
    let mut data = [0u8; 512];
    let n = build_signed_data(&mut data, session_id, user, service, pubkey_blob)?;
    // **用 `verify_strict`**：它拒绝弱公钥/非规范编码，比 `verify` 严。
    vk.verify_strict(&data[..n], &signature)
        .map_err(|_| AuthError::VerifyFailed)
}

// ---------------------------------------------------------------- ADR-412：认证闸（类型级）

/// **「这个连接已经过认证」的证明**。
///
/// ## 为什么它是个类型而不是一个 bool
///
/// §11.2 要的门禁是「每个会话建立路径都经过认证检查」。
/// 文本门禁只能证「某段代码出现过」，而**出现不等于生效**
/// （ADR-399 的 `drained_or_free` 就是这条教训）。
///
/// 这里改用**类型级**保证：
///
/// - `Verified` 的字段是**私有的**，且**没有 `pub fn new()`**；
/// - 唯一产出点是 [`verify_publickey`] 的成功分支。
///
/// 于是「拿不到 `Verified`」就等于「过不了认证」，而那是编译器保证的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verified<'a> {
    user: &'a [u8],
}

impl<'a> Verified<'a> {
    /// 这个证明属于哪个用户。
    ///
    /// 判据 A3：它必须与请求里的用户名一致 —— 否则会出现
    /// 「以 A 的身份认证、以 B 的身份建会话」。
    pub fn user(&self) -> &'a [u8] {
        self.user
    }
}

/// 一个**已认证**的会话。
///
/// **外部无法凭空构造它**：字段私有、无 `pub fn new()`。
/// 要拿到它就必须先有 [`Verified`]，而那只从 [`verify_publickey`] 来。
#[derive(Debug)]
pub struct Session<'a> {
    proof: Verified<'a>,
}

impl<'a> Session<'a> {
    /// 从认证证明建会话。**这是 `Session` 的唯一入口。**
    pub fn open(proof: Verified<'a>) -> Self {
        Self { proof }
    }

    /// 会话所属用户。
    pub fn user(&self) -> &'a [u8] {
        self.proof.user()
    }
}

/// **ADR-412**：验证公钥签名，成功则产出 [`Verified`]。
///
/// 与 [`verify_publickey`] 的区别：后者只回 `Result<(), _>`（没有凭据），
/// 这个回 `Result<Verified, _>` —— **凭据即权限**。
///
/// ## 判据 A4：不泄露用户是否存在
///
/// 本函数**不查用户表** —— 它只验签名。所以「用户不存在」与「签名不对」
/// 在**这一层**无法区分，都返回 `VerifyFailed`。
/// 用户表的存在性检查属于调用方，且 §7.6 要求它**也**返回同一个错误。
pub fn authenticate<'a>(
    pubkey_blob: &[u8],
    session_id: &[u8],
    user: &'a [u8],
    service: &[u8],
    sig: &[u8],
) -> Result<Verified<'a>, AuthError> {
    verify_publickey(pubkey_blob, session_id, user, service, sig)?;
    Ok(Verified { user })
}
