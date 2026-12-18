// This file is for testing, not final implementation yet.

import type { WidgetId } from "@seelen-ui/lib/types";
import { Icon } from "libs/ui/react/components/Icon/index.tsx";
import { Button, Modal } from "antd";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { WidgetConfiguration } from "../../resources/Widget/View.tsx";

interface Props {
  widgetId: WidgetId;
  monitorId: string;
  title: ReactNode;
}

export function WidgetSettingsModal({ widgetId, monitorId, title }: Props) {
  const [open, setOpen] = useState(false);
  const { t } = useTranslation();

  return (
    <>
      <Modal
        open={open}
        onCancel={() => setOpen(false)}
        onOk={() => setOpen(false)}
        title={title}
        footer={[
          <Button key="ok" type="primary" onClick={() => setOpen(false)}>
            {t("ok")}
          </Button>,
        ]}
        centered
      >
        <WidgetConfiguration widgetId={widgetId} monitorId={monitorId} />
      </Modal>
      <Button type="default" onClick={() => setOpen(true)}>
        <Icon iconName="RiSettings4Fill" />
      </Button>
    </>
  );
}
