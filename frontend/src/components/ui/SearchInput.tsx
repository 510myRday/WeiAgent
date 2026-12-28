import { forwardRef } from 'react';
import { useI18n } from '../../i18n';
import { IconButton } from './Button';
import { Search, X } from 'lucide-react';

export const SearchInput = forwardRef<HTMLInputElement, {
  id?: string;
  type?: 'text' | 'search';
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  label?: string;
  preventSubmit?: boolean;
  placement?: 'pane' | 'content';
}>(function SearchInput({
  id,
  type = 'text',
  value,
  onChange,
  placeholder,
  label = placeholder,
  preventSubmit = false,
  placement = 'pane',
}, ref) {
  const { t } = useI18n();
  return (
    <div className={`search-input${placement === 'content' ? ' search-input-content' : ''}`}>
      <Search size={16} aria-hidden="true" />
      <input ref={ref} id={id} type={type} onKeyDown={(event) => {
        if (preventSubmit && event.key === 'Enter' && !event.nativeEvent.isComposing) event.preventDefault();
        if (event.key === 'Escape' && value && !event.nativeEvent.isComposing) {
          event.stopPropagation();
          onChange('');
        }
      }} value={value} onChange={(event) => onChange(event.target.value)} placeholder={placeholder} aria-label={label} />
      {value && (
        <IconButton variant="ghost" size="sm" label={t('workspace.clearSearch', { field: label })} onClick={(event) => {
          event.currentTarget.parentElement?.querySelector('input')?.focus();
          onChange('');
        }}>
          <X size={15} />
        </IconButton>
      )}
    </div>
  );
});
