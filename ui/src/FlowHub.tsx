import { api, UpdateInfo } from "./api";
import { useT } from "./i18n";

/** First run: ask before anything is sent to FlowHub. Cannot be dismissed without an answer. */
export function ConsentDialog(props: { onAnswer: (on: boolean) => void }) {
  const t = useT();
  return (
    <div className="modal-backdrop">
      <div className="modal small hub" role="alertdialog" aria-modal>
        <header className="modal-head">
          <h2>{t("hub.consent.title")}</h2>
        </header>
        <div className="modal-body">
          <p>{t("hub.consent.body")}</p>
          <p className="muted small">{t("hub.consent.sent")}</p>
          <p className="muted small">{t("hub.consent.notSent")}</p>
          <p className="muted small">{t("hub.consent.later")}</p>
        </div>
        <footer className="modal-foot">
          <div className="spacer" />
          <button className="btn ghost" onClick={() => props.onAnswer(false)}>
            {t("hub.consent.no")}
          </button>
          <button className="btn primary" autoFocus onClick={() => props.onAnswer(true)}>
            {t("hub.consent.yes")}
          </button>
        </footer>
      </div>
    </div>
  );
}

/** A newer version exists. "Get it" opens the FlowHub page; the app never downloads or runs an installer. */
export function UpdateDialog(props: { update: UpdateInfo; current: string; onClose: () => void }) {
  const t = useT();
  const u = props.update;
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && props.onClose()}>
      <div className="modal small hub" role="dialog" aria-modal>
        <header className="modal-head">
          <h2>{t("hub.update.title", { version: u.version })}</h2>
        </header>
        <div className="modal-body">
          <p className="muted small">{t("hub.update.current", { version: props.current })}</p>
          {u.changelog && <pre className="hub-notes">{u.changelog}</pre>}
          <p className="muted small">{t("hub.update.get.desc")}</p>
        </div>
        <footer className="modal-foot">
          <button
            className="btn ghost"
            onClick={() => {
              api.hubSkip(u.version).catch(console.error);
              props.onClose();
            }}
          >
            {t("hub.update.skip")}
          </button>
          <div className="spacer" />
          <button className="btn ghost" onClick={props.onClose}>
            {t("hub.update.later")}
          </button>
          <button
            className="btn primary"
            autoFocus
            onClick={() => {
              api.hubOpen(u.releaseUrl).catch(console.error);
              props.onClose();
            }}
          >
            {t("hub.update.get")}
          </button>
        </footer>
      </div>
    </div>
  );
}
