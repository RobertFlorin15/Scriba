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
    let ctx_clone = ctx.clone();

    op.connect_ask_password(move |mount_op, message, default_user, default_domain, flags| {
        let kind = if flags.contains(gio::AskPasswordFlags::NEED_USERNAME) {
            AuthPromptKind::UsernameAndPassword
        } else {
            AuthPromptKind::Password
        };
        let prompt = AuthPrompt {
            title: "Authentication Required".into(),
            message: message.to_string(),
            kind,
            default_user: if default_user.is_empty() {
                None
            } else {
                Some(default_user.to_string())
            },
            default_domain: if default_domain.is_empty() {
                None
            } else {
                Some(default_domain.to_string())
            },
        };

        let (reply_tx, reply_rx) = async_channel::bounded(1);
        let req = AuthRequest {
            prompt,
            reply: reply_tx,
        };
        if auth_tx.try_send(req).is_err() {
            mount_op.reply(gio::MountOperationResult::Aborted);
            return;
        }

        let op_clone = mount_op.clone();
        ctx_clone.spawn_local(async move {
            match reply_rx.recv().await {
                Ok(AuthResponse::Credentials {
                    username,
                    domain,
                    password,
                    save_in_keyring,
                }) => {
                    if let Some(u) = username {
                        op_clone.set_username(Some(&u));
                    }
                    if let Some(d) = domain {
                        op_clone.set_domain(Some(&d));
                    }
                    op_clone.set_password(Some(&password));
                    op_clone.set_password_save(if save_in_keyring {
                        gio::PasswordSave::Permanently
                    } else {
                        gio::PasswordSave::ForSession
                    });
                    op_clone.reply(gio::MountOperationResult::Handled);
                }
                _ => {
                    op_clone.reply(gio::MountOperationResult::Aborted);
                }
            }
        });
    });

    op
}
