use gio::prelude::*;
use scriba_core::{AuthPrompt, AuthPromptKind, AuthRequest, AuthResponse};

/// Builds a non-blocking `gio::MountOperation` wired to the UI auth channel.
///
/// Signal callbacks never block the GLib `MainLoop`: they send an [`AuthRequest`]
/// and spawn a local future awaiting the reply before calling `mount_op.reply(...)`.
pub fn create_mount_operation(
    ctx: &glib::MainContext,
    auth_tx: async_channel::Sender<AuthRequest>,
) -> gio::MountOperation {
    let op = gio::MountOperation::new();
    let ctx_pw = ctx.clone();
    let auth_pw = auth_tx.clone();

    op.connect_ask_password(move |mount_op, message, default_user, default_domain, flags| {
        let anon_supported = flags.contains(gio::AskPasswordFlags::ANONYMOUS_SUPPORTED);
        let need_domain = flags.contains(gio::AskPasswordFlags::NEED_DOMAIN);
        let default_domain_owned = (!default_domain.is_empty()).then(|| default_domain.to_string());

        let kind = if flags.contains(gio::AskPasswordFlags::NEED_USERNAME) {
            AuthPromptKind::UsernameAndPassword
        } else {
            AuthPromptKind::Password
        };
        let prompt = AuthPrompt {
            title: "Authentication Required".into(),
            message: message.to_string(),
            kind,
            default_user: (!default_user.is_empty()).then(|| default_user.to_string()),
            default_domain: default_domain_owned.clone(),
        };

        let (reply_tx, reply_rx) = async_channel::bounded(1);
        let req = AuthRequest {
            prompt,
            reply: reply_tx,
        };
        if auth_pw.try_send(req).is_err() {
            mount_op.reply(gio::MountOperationResult::Aborted);
            return;
        }

        let op_clone = mount_op.clone();
        ctx_pw.spawn_local(async move {
            match reply_rx.recv().await {
                Ok(AuthResponse::Credentials {
                    username,
                    domain,
                    password,
                    save_in_keyring,
                }) => {
                    let empty_user = username.as_deref().is_none_or(str::is_empty);
                    if anon_supported && empty_user && password.is_empty() {
                        op_clone.set_anonymous(true);
                    } else {
                        if let Some(u) = username.as_deref().filter(|s| !s.is_empty()) {
                            op_clone.set_username(Some(u));
                        }
                        if let Some(d) = domain
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .or_else(|| need_domain.then_some(default_domain_owned.as_deref()).flatten())
                        {
                            op_clone.set_domain(Some(d));
                        }
                        op_clone.set_password(Some(&password));
                        op_clone.set_password_save(if save_in_keyring {
                            gio::PasswordSave::Permanently
                        } else {
                            gio::PasswordSave::ForSession
                        });
                    }
                    op_clone.reply(gio::MountOperationResult::Handled);
                }
                _ => {
                    op_clone.reply(gio::MountOperationResult::Aborted);
                }
            }
        });
    });

    let ctx_q = ctx.clone();
    op.connect_local("ask-question", false, move |args| {
        let mount_op = match args.first().and_then(|v| v.get::<gio::MountOperation>().ok()) {
            Some(op) => op,
            None => return None,
        };
        let message = args
            .get(1)
            .and_then(|v| v.get::<String>().ok())
            .unwrap_or_default();
        let choices: Vec<String> = args
            .get(2)
            .and_then(|v| {
                v.get::<Vec<String>>()
                    .ok()
                    .or_else(|| v.get::<glib::StrV>().ok().map(|sv| sv.into_iter().map(|s| s.to_string()).collect()))
            })
            .unwrap_or_default();

        let prompt = AuthPrompt {
            title: "Confirmation Required".into(),
            message,
            kind: AuthPromptKind::Question {
                choices: choices.clone(),
            },
            default_user: None,
            default_domain: None,
        };
        let (reply_tx, reply_rx) = async_channel::bounded(1);
        if auth_tx
            .try_send(AuthRequest {
                prompt,
                reply: reply_tx,
            })
            .is_err()
        {
            mount_op.reply(gio::MountOperationResult::Aborted);
            return None;
        }
        let op_clone = mount_op.clone();
        let choice_count = choices.len();
        ctx_q.spawn_local(async move {
            match reply_rx.recv().await {
                Ok(AuthResponse::Choice(idx)) if idx < choice_count => {
                    op_clone.set_choice(idx as i32);
                    op_clone.reply(gio::MountOperationResult::Handled);
                }
                _ => {
                    op_clone.reply(gio::MountOperationResult::Aborted);
                }
            }
        });
        None
    });

    op.connect_aborted(|_mount_op| {
        tracing::debug!("GVfs mount operation aborted by backend");
    });

    op
}
