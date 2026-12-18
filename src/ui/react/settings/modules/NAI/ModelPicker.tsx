import { AutoComplete } from "antd";
import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";

export interface ModelPickerOption {
  value?: string;
  label?: ReactNode;
  options?: ModelPickerOption[];
  disabled?: boolean;
}

interface ModelPickerProps {
  value: string;
  options: ModelPickerOption[];
  placeholder: string;
  disabled?: boolean;
  width?: number;
  className?: string;
  /** Called only when the trimmed value actually changes. */
  onCommit: (value: string) => void;
}

/**
 * Smart model picker: an editable input with the discovered model list as
 * suggestions. Unlike a plain Select it accepts a model id that /v1/models does
 * not advertise (private Azure deployments, aliases, future models), committing
 * on Enter, option select or blur.
 */
export function ModelPicker({
  value,
  options,
  placeholder,
  disabled,
  width = 220,
  className,
  onCommit,
}: ModelPickerProps) {
  const [draft, setDraft] = useState(value);
  const committed = useRef(value);

  useEffect(() => {
    committed.current = value;
    setDraft(value);
  }, [value]);

  function commit(next: string) {
    const trimmed = next.trim();
    setDraft(trimmed);
    if (trimmed === committed.current) return;
    committed.current = trimmed;
    onCommit(trimmed);
  }

  return (
    <AutoComplete
      className={className}
      style={{ width }}
      value={draft}
      options={options as never}
      placeholder={placeholder}
      disabled={disabled}
      allowClear
      onChange={(next) => setDraft(next)}
      onSelect={(next) => commit(String(next ?? ""))}
      onBlur={() => commit(draft)}
      onClear={() => commit("")}
      onInputKeyDown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          commit(draft);
        }
      }}
      filterOption={(input, option) => {
        if (!input) return true;
        const label = typeof option?.label === "string" ? option.label : "";
        const optionValue = typeof option?.value === "string" ? option.value : "";
        return `${label} ${optionValue}`.toLowerCase().includes(input.toLowerCase());
      }}
    />
  );
}
