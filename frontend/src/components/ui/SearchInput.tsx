import { forwardRef } from 'react';
import { useI18n } from '../../i18n';
import { IconButton } from './Button';
import { Search, X } from 'lucide-react';

export const SearchInput = forwardRef<HTMLInputElement, {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  label?: string;
  placement?: 'pane' | 'content';
}>(function SearchInput({
  value,
  onChange,
  placeholder,
  label = placeholder,
  placement = 'pane',
}, ref) {
  const { t } = useI18n();
  return (
    <div className={`search-input${placement === 'content' ? ' search-input-content' : ''}`}>
      <Search size={16} />
      <input ref={ref} type="text" onKeyDown={(event) => {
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
